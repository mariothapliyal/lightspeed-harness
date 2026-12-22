// Stands in for Apple's SwiftUI on Linux: buttons, fields, pickers, menus and forms.

public struct ButtonRole: Equatable, Sendable { public static let destructive = Self(), cancel = Self() }
public struct Button<Label: View>: Primitive {
    public nonisolated init(action: @escaping () -> Void, @ViewBuilder label: () -> Label) {}
    public nonisolated init(role: ButtonRole?, action: @escaping () -> Void, @ViewBuilder label: () -> Label) {}
}
extension Button where Label == Text {
    public nonisolated init(_ title: LocalizedStringKey, action: @escaping () -> Void) {}
    public nonisolated init(_ title: LocalizedStringKey, role: ButtonRole?, action: @escaping () -> Void) {}
    @_disfavoredOverload public nonisolated init<Title: StringProtocol>(_ title: Title, action: @escaping () -> Void) {}
    @_disfavoredOverload
    public nonisolated init<Title: StringProtocol>(_ title: Title, role: ButtonRole?, action: @escaping () -> Void) {}
}
public struct ButtonStyleConfiguration {
    public struct Label: Primitive {}
    public let role: ButtonRole?
    public let label: Label
    public let isPressed: Bool
}
@MainActor @preconcurrency public protocol ButtonStyle {
    associatedtype Body: View
    typealias Configuration = ButtonStyleConfiguration
    @ViewBuilder @MainActor @preconcurrency func makeBody(configuration: Configuration) -> Body
}
public struct SystemButtonStyle: Sendable {
    public static let plain = Self(), bordered = Self(), borderedProminent = Self(), borderless = Self(), link = Self()
}

public struct Label<Title: View, Icon: View>: Primitive {
    public nonisolated init(@ViewBuilder title: () -> Title, @ViewBuilder icon: () -> Icon) {}
}
extension Label where Title == Text, Icon == Image {
    public nonisolated init(_ title: LocalizedStringKey, systemImage: String) {}
    @_disfavoredOverload public nonisolated init<Name: StringProtocol>(_ title: Name, systemImage: String) {}
}

public struct TextField<Label: View>: Primitive {}
extension TextField where Label == Text {
    public nonisolated init(_ title: LocalizedStringKey, text: Binding<String>) {}
    public nonisolated init(_ title: LocalizedStringKey, text: Binding<String>, prompt: Text?) {}
    public nonisolated init(_ title: LocalizedStringKey, text: Binding<String>, axis: Axis) {}
    @_disfavoredOverload public nonisolated init<Title: StringProtocol>(_ title: Title, text: Binding<String>) {}
    @_disfavoredOverload public nonisolated init<Title: StringProtocol>(_ title: Title, text: Binding<String>, axis: Axis) {}
}
public struct Toggle<Label: View>: Primitive {
    public nonisolated init(isOn: Binding<Bool>, @ViewBuilder label: () -> Label) {}
}
extension Toggle where Label == Text {
    public nonisolated init(_ title: LocalizedStringKey, isOn: Binding<Bool>) {}
    @_disfavoredOverload public nonisolated init<Title: StringProtocol>(_ title: Title, isOn: Binding<Bool>) {}
}
public struct Picker<Label: View, Selection: Hashable, Content: View>: Primitive {
    public nonisolated init(selection: Binding<Selection>, @ViewBuilder content: () -> Content, @ViewBuilder label: () -> Label) {}
}
extension Picker where Label == Text {
    public nonisolated init(_ title: LocalizedStringKey, selection: Binding<Selection>, @ViewBuilder content: () -> Content) {}
    @_disfavoredOverload
    public nonisolated init<Title: StringProtocol>(_ title: Title, selection: Binding<Selection>, @ViewBuilder content: () -> Content) {}
}
public struct DisclosureGroup<Label: View, Content: View>: Primitive {
    public nonisolated init(@ViewBuilder content: @escaping () -> Content, @ViewBuilder label: () -> Label) {}
    public nonisolated init(isExpanded: Binding<Bool>, @ViewBuilder content: @escaping () -> Content, @ViewBuilder label: () -> Label) {}
}
extension DisclosureGroup where Label == Text {
    public nonisolated init(_ title: LocalizedStringKey, @ViewBuilder content: @escaping () -> Content) {}
    public nonisolated init(_ title: LocalizedStringKey, isExpanded: Binding<Bool>, @ViewBuilder content: @escaping () -> Content) {}
}
public struct ProgressView<Label: View>: Primitive {
    public nonisolated init() where Label == EmptyView {}
    public nonisolated init(_ title: LocalizedStringKey) where Label == Text {}
}
public struct Menu<Label: View, Content: View>: Primitive {
    public nonisolated init(@ViewBuilder content: () -> Content, @ViewBuilder label: () -> Label) {}
}
extension Menu where Label == Text {
    public nonisolated init(_ title: LocalizedStringKey, @ViewBuilder content: () -> Content) {}
    @_disfavoredOverload public nonisolated init<Title: StringProtocol>(_ title: Title, @ViewBuilder content: () -> Content) {}
}
/// macOS 14. The app opens it behind `if #available`, which Linux cannot check.
public struct SettingsLink<Label: View>: Primitive { public nonisolated init(@ViewBuilder label: () -> Label) {} }

// MARK: Forms

public struct Form<Content: View>: Primitive { public nonisolated init(@ViewBuilder content: () -> Content) {} }
public struct Section<Header: View, Content: View, Footer: View>: Primitive {
    public nonisolated init(@ViewBuilder content: () -> Content, @ViewBuilder header: () -> Header, @ViewBuilder footer: () -> Footer) {}
}
extension Section where Footer == EmptyView {
    public nonisolated init(@ViewBuilder content: () -> Content, @ViewBuilder header: () -> Header) {}
}
extension Section where Header == EmptyView {
    public nonisolated init(@ViewBuilder content: () -> Content, @ViewBuilder footer: () -> Footer) {}
}
extension Section where Header == EmptyView, Footer == EmptyView {
    public nonisolated init(@ViewBuilder content: () -> Content) {}
}
extension Section where Header == Text, Footer == EmptyView {
    public nonisolated init(_ title: LocalizedStringKey, @ViewBuilder content: () -> Content) {}
    @_disfavoredOverload public nonisolated init<Title: StringProtocol>(_ title: Title, @ViewBuilder content: () -> Content) {}
}
public struct LabeledContent<Label: View, Content: View>: Primitive {
    public nonisolated init(@ViewBuilder content: () -> Content, @ViewBuilder label: () -> Label) {}
}
extension LabeledContent where Label == Text {
    public nonisolated init(_ title: LocalizedStringKey, @ViewBuilder content: () -> Content) {}
    @_disfavoredOverload public nonisolated init<Title: StringProtocol>(_ title: Title, @ViewBuilder content: () -> Content) {}
}
extension LabeledContent where Label == Text, Content == Text {
    public nonisolated init<Value: StringProtocol>(_ title: LocalizedStringKey, value: Value) {}
    @_disfavoredOverload public nonisolated init<Title: StringProtocol, Value: StringProtocol>(_ title: Title, value: Value) {}
}

// MARK: Keys, and the styles and sizes modifiers take

public struct KeyEquivalent: Sendable, ExpressibleByExtendedGraphemeClusterLiteral {
    public init(_ character: Character) {}
    public init(extendedGraphemeClusterLiteral character: Character) {}
    public static let `return` = Self("\r"), space = Self(" "), delete = Self("\u{8}")
}
public struct EventModifiers: OptionSet, Sendable {
    public let rawValue: Int
    public init(rawValue: Int) { self.rawValue = rawValue }
    public static let command = Self(rawValue: 1), shift = Self(rawValue: 2), option = Self(rawValue: 4)
    public static let control = Self(rawValue: 8)
}
public struct KeyboardShortcut: Sendable {
    public init(_ key: KeyEquivalent, modifiers: EventModifiers = .command) {}
    public static let defaultAction = Self(.return), cancelAction = Self("\u{1B}")
}

public struct TextFieldStyle: Sendable { public static let plain = Self() }
public struct PickerStyle: Sendable { public static let segmented = Self(), menu = Self(), inline = Self() }
public struct ToggleStyle: Sendable { public static let checkbox = Self(), `switch` = Self() }
public struct MenuStyle: Sendable { public static let borderlessButton = Self() }
public struct LabelStyle: Sendable { public static let iconOnly = Self(), titleAndIcon = Self() }
public struct FormStyle: Sendable { public static let grouped = Self() }
public struct TextSelectability: Sendable { public static let enabled = Self(), disabled = Self() }
public enum ControlSize: Sendable { case mini, small, regular, large }
public enum Visibility: Sendable { case automatic, visible, hidden }
public enum TextAlignment: Sendable { case leading, center, trailing }
public struct AccessibilityChildBehavior: Sendable { public static let contain = Self(), combine = Self(), ignore = Self() }
public struct AccessibilityTraits: OptionSet, Sendable {
    public let rawValue: Int
    public init(rawValue: Int) { self.rawValue = rawValue }
    public static let isSelected = Self(rawValue: 1), isButton = Self(rawValue: 2), isHeader = Self(rawValue: 4)
}
