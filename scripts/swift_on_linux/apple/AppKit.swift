// Stands in for Apple's AppKit on Linux, to check types only. Nothing here runs. See README.md.
@_exported import CoreGraphics
import Darwin
@_exported import Foundation
@_exported import UniformTypeIdentifiers

// MARK: What a Mac gives with Foundation and Dispatch
//
// These are declared here because AppKit hands Foundation on: a file that sees Foundation through AppKit alone
// finds these names first, so the app's sources need no change to be checked on Linux.

public struct Selector: Sendable { public init(_ name: String) {} }
open class NSObject: Foundation.NSObject {
    nonisolated open func responds(to selector: Selector!) -> Bool { false }
    nonisolated open func forwardingTarget(for selector: Selector!) -> Any? { nil }
}
open class NSMutableAttributedString: Foundation.NSMutableAttributedString {
    public init() { super.init(string: "") }
    public override init(attributedString: NSAttributedString) { super.init(attributedString: attributedString) }
    public required init?(coder: NSCoder) { fatalError() }
}
public typealias DispatchSourceFileSystemObject = Darwin.DispatchSourceFileSystemObject

// MARK: Application, windows and panels

@MainActor open class NSResponder: NSObject { public nonisolated override init() {} }

@MainActor public class NSApplication: NSResponder {
    public static let shared = NSApplication()
    public nonisolated static let didBecomeActiveNotification = Notification.Name("didBecomeActive")
    public enum TerminateReply: Sendable { case terminateCancel, terminateNow, terminateLater }
    public enum ActivationPolicy: Sendable { case regular, accessory }
    public var windows: [NSWindow] { [] }
    public var keyWindow: NSWindow? { nil }
    public var mainWindow: NSWindow? { nil }
    public var appearance: NSAppearance?
    public func terminate(_ sender: Any?) {}
    public func activate(ignoringOtherApps: Bool) {}
    @discardableResult public func setActivationPolicy(_ policy: ActivationPolicy) -> Bool { true }
    @discardableResult public func sendAction(_ action: Selector, to target: Any?, from sender: Any?) -> Bool { true }
    public func run() {}
}
@MainActor public var NSApp: NSApplication! { NSApplication.shared }
@MainActor public protocol NSApplicationDelegate: NSObjectProtocol {}

@MainActor public class NSWindow: NSResponder {
    public struct ModalResponse: Equatable, Sendable {
        let code: Int
        public static let OK = Self(code: 1), alertFirstButtonReturn = Self(code: 1000), alertSecondButtonReturn = Self(code: 1001)
    }
    public struct StyleMask: OptionSet, Sendable {
        public let rawValue: Int
        public init(rawValue: Int) { self.rawValue = rawValue }
        public static let titled = Self(rawValue: 1), closable = Self(rawValue: 2)
    }
    public weak var delegate: (any NSWindowDelegate)?
    public var attachedSheet: NSWindow? { nil }
    public var firstResponder: NSResponder? { nil }
    public var title = ""
    public var styleMask: StyleMask = []
    public nonisolated override init() {}
    public init(contentViewController: NSViewController) {}
    @discardableResult public func makeFirstResponder(_ responder: NSResponder?) -> Bool { true }
    public func setContentSize(_ size: NSSize) {}
    public func beginSheet(_ sheet: NSWindow, completionHandler: ((ModalResponse) -> Void)? = nil) {}
    public func endSheet(_ sheet: NSWindow) {}
    public func close() {}
}
/// `windowShouldClose` is optional in Apple's protocol, which Linux cannot declare. Asked of a delegate it is
/// an optional closure here; a class's own `func windowShouldClose(_:)` is not checked against it.
@MainActor public protocol NSWindowDelegate: NSObjectProtocol { nonisolated func responds(to selector: Selector!) -> Bool }
extension NSWindowDelegate { public var windowShouldClose: ((NSWindow) -> Bool)? { nil } }

public class NSPanel: NSWindow {}
@MainActor open class NSViewController: NSResponder { public var view = NSView(frame: .zero) }

@MainActor public class NSAlert: NSObject {
    public enum Style: Sendable { case warning, critical, informational }
    public override init() {}
    public init(error: any Error) {}
    public var alertStyle = Style.warning
    public var messageText = "", informativeText = ""
    public var buttons: [NSButton] { [] }
    @discardableResult public func addButton(withTitle title: String) -> NSButton { NSButton(frame: .zero) }
    @discardableResult public func runModal() -> NSWindow.ModalResponse { .OK }
}

public class NSSavePanel: NSPanel {
    public var url: URL? { nil }
    public var message: String! = "", prompt: String! = ""
    public var nameFieldStringValue = ""
    public var allowedContentTypes: [UTType] = []
    public var canCreateDirectories = true
    public func runModal() -> ModalResponse { .OK }
}
public class NSOpenPanel: NSSavePanel {
    public var canChooseFiles = true, canChooseDirectories = false, allowsMultipleSelection = false
}

// MARK: Views and events

@MainActor open class NSView: NSResponder {
    public init(frame: NSRect = .zero) {}
    public var window: NSWindow? { nil }
    public var frame = NSRect.zero, bounds = NSRect.zero
    public var fittingSize: NSSize { .zero }
    public var appearance: NSAppearance?
    public var trackingAreas: [NSTrackingArea] { [] }
    public func addTrackingArea(_ area: NSTrackingArea) {}
    public func removeTrackingArea(_ area: NSTrackingArea) {}
    public func convert(_ point: NSPoint, from view: NSView?) -> NSPoint { point }
    public func isDescendant(of view: NSView) -> Bool { false }
    open func viewDidMoveToWindow() {}
    open func updateTrackingAreas() {}
    open func acceptsFirstMouse(for event: NSEvent?) -> Bool { false }
    open func mouseDown(with event: NSEvent) {}
    open func mouseDragged(with event: NSEvent) {}
    open func mouseMoved(with event: NSEvent) {}
    open func mouseExited(with event: NSEvent) {}
    open func knowsPageRange(_ range: NSRangePointer) -> Bool { false }
    open func rectForPage(_ page: Int) -> NSRect { .zero }
    open func drawPageBorder(with borderSize: NSSize) {}
}
public class NSButton: NSView { public var hasDestructiveAction = false, keyEquivalent = "" }
public class NSTrackingArea: NSObject {
    public struct Options: OptionSet, Sendable {
        public let rawValue: Int
        public init(rawValue: Int) { self.rawValue = rawValue }
        public static let mouseMoved = Self(rawValue: 1), mouseEnteredAndExited = Self(rawValue: 2)
        public static let activeInKeyWindow = Self(rawValue: 4), inVisibleRect = Self(rawValue: 8)
    }
    public init(rect: NSRect, options: Options, owner: Any?, userInfo: [AnyHashable: Any]? = nil) {}
}
public class NSEvent: NSObject { public var locationInWindow: NSPoint { .zero } }
@MainActor public class NSCursor: NSObject {
    public static let pointingHand = NSCursor()
    public func push() {}
    public static func pop() {}
}
public class NSItemProvider: NSObject {
    @discardableResult public func loadObject<Item>(
        ofClass type: Item.Type, completionHandler: @escaping @Sendable (Item?, (any Error)?) -> Void
    ) -> Progress { Progress(totalUnitCount: 1) }
}

// MARK: Workspace and pasteboard

public class NSWorkspace: NSObject, @unchecked Sendable {
    public static let shared = NSWorkspace()
    public static let didWakeNotification = Notification.Name("didWake")
    public var notificationCenter: NotificationCenter { .default }
    @discardableResult public func open(_ url: URL) -> Bool { true }
    public func activateFileViewerSelecting(_ urls: [URL]) {}
}
public class NSPasteboard: NSObject, @unchecked Sendable {
    public struct PasteboardType: Sendable { public static let string = Self() }
    public static let general = NSPasteboard()
    @discardableResult public func clearContents() -> Int { 0 }
    @discardableResult public func setString(_ string: String, forType type: PasteboardType) -> Bool { true }
}

// MARK: Colour, fonts and text

public class NSAppearance: NSObject, @unchecked Sendable {
    public struct Name: Hashable, Sendable {
        let name: String
        public static let aqua = Self(name: "aqua"), darkAqua = Self(name: "darkAqua")
    }
    public init?(named name: Name) {}
    public func bestMatch(from names: [Name]) -> Name? { nil }
}
public class NSColor: NSObject, @unchecked Sendable {
    public static let black = NSColor(white: 0, alpha: 1), white = NSColor(white: 1, alpha: 1)
    public init(white: CGFloat, alpha: CGFloat) {}
    public init(srgbRed red: CGFloat, green: CGFloat, blue: CGFloat, alpha: CGFloat) {}
    public init(name: String?, dynamicProvider: @escaping (NSAppearance) -> NSColor) {}
    public func setFill() {}
}
public class NSFont: NSObject, @unchecked Sendable {
    public struct Weight: Hashable, Sendable {
        let weight: Int
        public static let regular = Self(weight: 0), medium = Self(weight: 1), semibold = Self(weight: 2), bold = Self(weight: 3)
    }
    public class func systemFont(ofSize size: CGFloat, weight: Weight) -> NSFont { NSFont() }
    public class func monospacedSystemFont(ofSize size: CGFloat, weight: Weight) -> NSFont { NSFont() }
}
extension NSAttributedString.Key {
    public static let font = Self("font"), foregroundColor = Self("foregroundColor"), paragraphStyle = Self("paragraphStyle")
}
extension NSString {
    public func size(withAttributes attributes: [NSAttributedString.Key: Any]?) -> NSSize { .zero }
    public func draw(at point: NSPoint, withAttributes attributes: [NSAttributedString.Key: Any]?) {}
}
extension NSRect { public func fill() {} }

public typealias NSRangePointer = UnsafeMutablePointer<NSRange>
public class NSTextStorage: NSMutableAttributedString {
    public func addLayoutManager(_ manager: NSLayoutManager) {}
}
public class NSLayoutManager: NSObject {
    public func addTextContainer(_ container: NSTextContainer) {}
    public func ensureLayout(for container: NSTextContainer) {}
    public func usedRect(for container: NSTextContainer) -> NSRect { .zero }
    public func glyphRange(for container: NSTextContainer) -> NSRange { NSRange() }
    public func enumerateLineFragments(
        forGlyphRange range: NSRange,
        using block: @escaping (NSRect, NSRect, NSTextContainer, NSRange, UnsafeMutablePointer<ObjCBool>) -> Void
    ) {}
}
public class NSTextContainer: NSObject {
    public init(size: NSSize) {}
    public var lineFragmentPadding: CGFloat = 0
    public var widthTracksTextView = false
}
open class NSTextView: NSView {
    public init(frame: NSRect, textContainer: NSTextContainer?) { super.init(frame: frame) }
    public var isEditable = true, isSelectable = true, drawsBackground = true
    public var isVerticallyResizable = false, isHorizontallyResizable = false
    public var backgroundColor = NSColor.black
    public var textContainerInset = NSSize.zero
    public var textStorage: NSTextStorage? { nil }
    public var layoutManager: NSLayoutManager? { nil }
    public var textContainer: NSTextContainer? { nil }
    public func setAccessibilityLabel(_ label: String?) {}
}
public class NSMutableParagraphStyle: NSObject {
    public var paragraphSpacing: CGFloat = 0, paragraphSpacingBefore: CGFloat = 0
    public var textBlocks: [NSTextBlock] = []
}
public class NSTextBlock: NSObject {
    public enum ValueType: Sendable { case absoluteValueType, percentageValueType }
    public enum Layer: Sendable { case padding, border, margin }
    public var backgroundColor: NSColor?
    public func setContentWidth(_ width: CGFloat, type: ValueType) {}
    public func setWidth(_ width: CGFloat, type: ValueType, for layer: Layer) {}
    public func setBorderColor(_ color: NSColor?) {}
}
public class NSTextTable: NSTextBlock {
    public enum LayoutAlgorithm: Sendable { case automaticLayoutAlgorithm, fixedLayoutAlgorithm }
    public var numberOfColumns = 0, collapsesBorders = false, layoutAlgorithm = LayoutAlgorithm.automaticLayoutAlgorithm
}
public class NSTextTableBlock: NSTextBlock {
    public init(table: NSTextTable, startingRow: Int, rowSpan: Int, startingColumn: Int, columnSpan: Int) {}
}

// MARK: Printing

public class NSPrintInfo: NSObject, NSCopying {
    public enum PaginationMode: Sendable { case automatic, fit, clip }
    public enum PaperOrientation: Sendable { case portrait, landscape }
    public struct JobDisposition: Sendable { public static let save = Self() }
    public struct AttributeKey: Sendable {
        public let rawValue: String
        public static let jobSavingURL = Self(rawValue: "NSPrintJobSavingURL")
    }
    public final class Dictionary { public func setValue(_ value: Any?, forKey key: String) {} }
    nonisolated(unsafe) public static let shared = NSPrintInfo()
    public var paperSize = NSSize.zero, orientation = PaperOrientation.portrait
    public var topMargin: CGFloat = 0, bottomMargin: CGFloat = 0, leftMargin: CGFloat = 0, rightMargin: CGFloat = 0
    public var horizontalPagination = PaginationMode.automatic, verticalPagination = PaginationMode.automatic
    public var isHorizontallyCentered = true, isVerticallyCentered = true
    public var jobDisposition = JobDisposition()
    public func dictionary() -> Dictionary { Dictionary() }
    public func copy(with zone: NSZone? = nil) -> Any { self }
}
@MainActor public class NSPrintOperation: NSObject {
    public static var current: NSPrintOperation? { nil }
    public init(view: NSView, printInfo: NSPrintInfo) {}
    public var jobTitle: String?
    public var showsPrintPanel = true, showsProgressPanel = true
    public var currentPage: Int { 1 }
    public var pageRange: NSRange { NSRange() }
    @discardableResult public func run() -> Bool { true }
}
public class NSGraphicsContext: NSObject {
    public static var current: NSGraphicsContext? { nil }
    public var isFlipped: Bool { false }
}
