// Stands in for Apple's SwiftUI on Linux: the app, its windows and menus, and AppKit views inside SwiftUI.

@MainActor @preconcurrency public protocol Scene {
    associatedtype Body: Scene
    @SceneBuilder @MainActor @preconcurrency var body: Body { get }
}
extension Never: Scene {}
public struct SceneStandIn: Scene {
    nonisolated init() {}
    public var body: Never { fatalError() }
}
@resultBuilder public struct SceneBuilder {
    public static func buildExpression<Content: Scene>(_ scene: Content) -> Content { scene }
    public static func buildBlock<Content: Scene>(_ scene: Content) -> Content { scene }
    public static func buildBlock<First: Scene, Second: Scene>(_ first: First, _ second: Second) -> some Scene { SceneStandIn() }
}
@MainActor @preconcurrency public protocol App {
    associatedtype Body: Scene
    @SceneBuilder @MainActor @preconcurrency var body: Body { get }
    init()
}
extension App { public static func main() {} }

public struct Window<Content: View>: Scene {
    public nonisolated init(_ title: LocalizedStringKey, id: String, @ViewBuilder content: () -> Content) {}
    public var body: Never { fatalError() }
}
public struct Settings<Content: View>: Scene {
    public nonisolated init(@ViewBuilder content: () -> Content) {}
    public var body: Never { fatalError() }
}
public struct WindowStyle: Sendable { public static let hiddenTitleBar = Self() }
extension Scene {
    public nonisolated func windowStyle(_ style: WindowStyle) -> some Scene { SceneStandIn() }
    public nonisolated func defaultSize(width: CGFloat, height: CGFloat) -> some Scene { SceneStandIn() }
    public nonisolated func commands<Content: Commands>(@CommandsBuilder content: () -> Content) -> some Scene { SceneStandIn() }
}

@MainActor @preconcurrency public protocol Commands {
    associatedtype Body: Commands
    @CommandsBuilder @MainActor @preconcurrency var body: Body { get }
}
extension Never: Commands {}
public struct CommandsStandIn: Commands {
    nonisolated init() {}
    public var body: Never { fatalError() }
}
@resultBuilder public struct CommandsBuilder {
    public static func buildExpression<Content: Commands>(_ commands: Content) -> Content { commands }
    public static func buildBlock<Content: Commands>(_ commands: Content) -> Content { commands }
    public static func buildBlock<each Content: Commands>(_ commands: repeat each Content) -> CommandsStandIn { .init() }
}
public struct CommandGroupPlacement: Sendable {
    public static let appInfo = Self(), newItem = Self(), sidebar = Self(), help = Self()
}
public struct CommandGroup<Content: View>: Commands {
    public nonisolated init(after group: CommandGroupPlacement, @ViewBuilder addition: () -> Content) {}
    public nonisolated init(replacing group: CommandGroupPlacement, @ViewBuilder addition: () -> Content) {}
    public var body: Never { fatalError() }
}
public struct CommandMenu<Content: View>: Commands {
    public nonisolated init(_ title: LocalizedStringKey, @ViewBuilder content: () -> Content) {}
    public var body: Never { fatalError() }
}

@MainActor @preconcurrency public protocol NSViewRepresentable: View where Body == Never {
    associatedtype NSViewType: NSView
    typealias Context = NSViewRepresentableContext<Self>
    @MainActor @preconcurrency func makeNSView(context: Context) -> NSViewType
    @MainActor @preconcurrency func updateNSView(_ view: NSViewType, context: Context)
}
extension NSViewRepresentable { public var body: Never { fatalError() } }
@MainActor @preconcurrency public struct NSViewRepresentableContext<Representable: NSViewRepresentable> {}

public class NSHostingController<Content: View>: NSViewController { public init(rootView: Content) { super.init() } }
public class NSHostingView<Content: View>: NSView { public init(rootView: Content) { super.init(frame: .zero) } }

@MainActor @preconcurrency @propertyWrapper public struct NSApplicationDelegateAdaptor<Delegate: NSObject & NSApplicationDelegate> {
    public init(_ type: Delegate.Type = Delegate.self) {}
    public var wrappedValue: Delegate { fatalError() }
}
