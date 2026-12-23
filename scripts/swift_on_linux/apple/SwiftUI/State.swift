// Stands in for Apple's SwiftUI and Combine on Linux: state, bindings and the environment.
// Only types are checked against these files; nothing here runs. See ../README.md.
@_exported import AppKit

public final class ObservableObjectPublisher: Sendable {
    public func send() {}
}

public protocol ObservableObject: AnyObject { var objectWillChange: ObservableObjectPublisher { get } }
extension ObservableObject {
    public var objectWillChange: ObservableObjectPublisher { ObservableObjectPublisher() }
}

@propertyWrapper public struct Published<Value> {
    var held: Value
    public init(wrappedValue: Value) { held = wrappedValue }
    public struct Publisher {}
    public var projectedValue: Publisher { get { Publisher() } set {} }
    @available(*, unavailable, message: "@Published is for the properties of a class")
    public var wrappedValue: Value { get { fatalError() } set { fatalError() } }
    public static subscript<Owner: AnyObject>(
        _enclosingInstance owner: Owner, wrapped _: ReferenceWritableKeyPath<Owner, Value>,
        storage storage: ReferenceWritableKeyPath<Owner, Published<Value>>
    ) -> Value {
        get { owner[keyPath: storage].held }
        set { owner[keyPath: storage].held = newValue }
    }
}

@propertyWrapper public struct State<Value> {
    var held: Value
    public init(wrappedValue: Value) { held = wrappedValue }
    public init(initialValue: Value) { held = initialValue }
    public var wrappedValue: Value { get { held } nonmutating set {} }
    public var projectedValue: Binding<Value> { Binding(get: { held }, set: { _ in }) }
}
extension State where Value: ExpressibleByNilLiteral { public init() { self.init(initialValue: nil) } }

@propertyWrapper @dynamicMemberLookup public struct Binding<Value> {
    let read: () -> Value
    let write: (Value) -> Void
    public init(get: @escaping () -> Value, set: @escaping (Value) -> Void) { (read, write) = (get, set) }
    /// What lets a closure take `$row`.
    public init(projectedValue: Binding<Value>) { self = projectedValue }
    public init<Wrapped>(_ base: Binding<Wrapped>) where Value == Wrapped? { self.init(get: { base.read() }, set: { _ in }) }
    public var wrappedValue: Value { get { read() } nonmutating set { write(newValue) } }
    public var projectedValue: Binding<Value> { self }
    public subscript<Part>(dynamicMember path: WritableKeyPath<Value, Part>) -> Binding<Part> {
        Binding<Part>(get: { read()[keyPath: path] }, set: { _ in })
    }
}
extension Binding: @unchecked Sendable where Value: Sendable {}
extension Binding: Identifiable where Value: Identifiable { public var id: Value.ID { wrappedValue.id } }
extension Binding: Sequence where Value: MutableCollection {
    public typealias Element = Binding<Value.Element>
    public typealias Iterator = IndexingIterator<Binding<Value>>
}
extension Binding: Collection where Value: MutableCollection {
    public typealias Index = Value.Index
    public var startIndex: Value.Index { wrappedValue.startIndex }
    public var endIndex: Value.Index { wrappedValue.endIndex }
    public func index(after index: Value.Index) -> Value.Index { wrappedValue.index(after: index) }
    public subscript(position: Value.Index) -> Binding<Value.Element> {
        Binding<Value.Element>(get: { read()[position] }, set: { _ in })
    }
}

@MainActor @preconcurrency @propertyWrapper public struct StateObject<Object: ObservableObject> {
    public nonisolated init(wrappedValue: @autoclosure @escaping () -> Object) {}
    public var wrappedValue: Object { fatalError() }
    public var projectedValue: ObservedObject<Object>.Wrapper { .init(object: wrappedValue) }
}

@MainActor @preconcurrency @propertyWrapper public struct ObservedObject<Object: ObservableObject> {
    public var wrappedValue: Object
    public init(wrappedValue: Object) { self.wrappedValue = wrappedValue }
    public var projectedValue: Wrapper { .init(object: wrappedValue) }

    @MainActor @preconcurrency @dynamicMemberLookup public struct Wrapper {
        let object: Object
        public subscript<Part>(dynamicMember path: ReferenceWritableKeyPath<Object, Part>) -> Binding<Part> {
            let object = object
            return Binding(get: { object[keyPath: path] }, set: { object[keyPath: path] = $0 })
        }
    }
}

@MainActor @preconcurrency @propertyWrapper public struct EnvironmentObject<Object: ObservableObject> {
    public nonisolated init() {}
    public var wrappedValue: Object { fatalError() }
    public var projectedValue: ObservedObject<Object>.Wrapper { .init(object: wrappedValue) }
}

public protocol EnvironmentKey {
    associatedtype Value
    static var defaultValue: Value { get }
}

public struct EnvironmentValues {
    public init() {}
    public subscript<Key: EnvironmentKey>(key: Key.Type) -> Key.Value { get { Key.defaultValue } set {} }
    public var accessibilityReduceMotion: Bool { false }
    public var isEnabled: Bool { get { true } set {} }
    public var colorScheme: ColorScheme { get { .light } set {} }
    @MainActor public var dismiss: DismissAction { DismissAction() }
}

@MainActor @preconcurrency public struct DismissAction {
    nonisolated init() {}
    public func callAsFunction() {}
}

public enum ColorScheme: Sendable { case light, dark }

@propertyWrapper public struct Environment<Value> {
    public init(_ path: KeyPath<EnvironmentValues, Value>) {}
    public var wrappedValue: Value { fatalError() }
}

@propertyWrapper public struct AppStorage<Value> {
    init(none: Void) {}
    public var wrappedValue: Value { get { fatalError() } nonmutating set {} }
    public var projectedValue: Binding<Value> { Binding(get: { fatalError() }, set: { _ in }) }
}
extension AppStorage {
    public init(wrappedValue: Value, _ key: String) where Value == Bool { self.init(none: ()) }
    public init(wrappedValue: Value, _ key: String) where Value == Int { self.init(none: ()) }
    public init(wrappedValue: Value, _ key: String) where Value == Double { self.init(none: ()) }
    public init(wrappedValue: Value, _ key: String) where Value == String { self.init(none: ()) }
}

@propertyWrapper public struct FocusState<Value: Hashable> {
    public init() where Value == Bool {}
    public init<Wrapped>() where Value == Wrapped?, Wrapped: Hashable {}
    public var wrappedValue: Value { get { fatalError() } nonmutating set {} }
    public var projectedValue: Binding { Binding(none: ()) }

    @propertyWrapper public struct Binding {
        init(none: Void) {}
        public var wrappedValue: Value { get { fatalError() } nonmutating set {} }
    }
}

@propertyWrapper public struct Namespace {
    public init() {}
    public var wrappedValue: ID { ID() }
    public struct ID: Hashable, Sendable {}
}
