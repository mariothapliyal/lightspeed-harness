import AppKit
import SwiftUI

// Asking before work is lost. What each step would lose is decided by `OpenWork` (HarnessModels.swift);
// this file reads what is open now, asks, and stands at the ways out: quit, closing the window, an
// update, another workspace, another page and another interface theme.

extension WorkspaceStore {
    var openWork: OpenWork {
        OpenWork(
            unsavedDesigns: designEditor.unsavedDesigns,
            // Every form, question and dialog of the main window is a sheet attached to it.
            formOpen: NSApp?.windows.contains { $0.attachedSheet != nil } ?? false,
            commands: busy.values.sorted(),
            agentRunning: designAgentRunning
        )
    }

    /// True when `step` loses nothing, or the person says to go on.
    func mayLeave(_ step: OpenWork.Step) -> Bool {
        let lost = openWork.lost(by: step)
        guard !lost.isEmpty else { return true }
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = step.question
        alert.informativeText = lost.joined(separator: "\n")
        // The first button is the one Return presses, so it is the one that loses nothing.
        alert.addButton(withTitle: "Keep Working")
        alert.addButton(withTitle: step.goOn).hasDestructiveAction = true
        return alert.runModal() == .alertSecondButtonReturn
    }

    /// Goes to a page from a menu command, which works while a form is open over the page it belongs to.
    func open(_ page: Route) {
        guard page != route, mayLeave(.page) else { return }
        route = page
    }

    /// Sets the interface theme, which builds the window again.
    func setTheme(_ theme: InterfaceTheme) {
        guard theme != ThemeSpec.current.theme, mayLeave(.theme) else { return }
        UserDefaults.standard.set(theme.rawValue, forKey: SettingsKey.theme)
    }
}

@MainActor
final class HarnessAppDelegate: NSObject, NSApplicationDelegate {
    weak var store: WorkspaceStore?
    /// Set once the person has agreed to restart for an update, so the quit does not ask again.
    var agreedToQuit = false
    /// Held here because a window does not keep its delegate.
    private var closeGuard: WindowCloseGuard?

    func mayLeave(_ step: OpenWork.Step) -> Bool { store?.mayLeave(step) ?? true }

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        agreedToQuit || mayLeave(.quit) ? .terminateNow : .terminateCancel
    }

    /// Asks before the main window closes, from now on.
    func watch(_ window: NSWindow) {
        guard !(window.delegate is WindowCloseGuard) else { return }
        let guarding = WindowCloseGuard(passingTo: window.delegate) { [weak self] in self?.mayCloseWindow() ?? true }
        closeGuard = guarding
        window.delegate = guarding
    }

    /// Closing the app's only window quits the app. So that the person is asked once, and while the
    /// window is still there, a close that would lose something is made a quit.
    private func mayCloseWindow() -> Bool {
        guard let store, !store.openWork.lost(by: .quit).isEmpty else { return true }
        NSApp.terminate(nil)
        return false
    }
}

/// Stands in front of SwiftUI's own delegate of the main window to answer whether it may close, and
/// passes everything else on to it.
@MainActor
private final class WindowCloseGuard: NSObject, NSWindowDelegate {
    nonisolated(unsafe) private weak var next: (any NSWindowDelegate)?
    private let mayClose: @MainActor () -> Bool

    init(passingTo next: (any NSWindowDelegate)?, mayClose: @escaping @MainActor () -> Bool) {
        self.next = next
        self.mayClose = mayClose
        super.init()
    }

    func windowShouldClose(_ sender: NSWindow) -> Bool {
        guard mayClose() else { return false }
        return next?.windowShouldClose?(sender) ?? true
    }

    nonisolated override func responds(to aSelector: Selector!) -> Bool {
        super.responds(to: aSelector) || next?.responds(to: aSelector) == true
    }

    nonisolated override func forwardingTarget(for aSelector: Selector!) -> Any? {
        if let next, next.responds(to: aSelector) { return next }
        return super.forwardingTarget(for: aSelector)
    }
}

/// Gives the window a view is placed in, once SwiftUI has finished placing it.
struct WindowReader: NSViewRepresentable {
    let found: @MainActor (NSWindow) -> Void

    func makeNSView(context: Context) -> WindowReaderView {
        let view = WindowReaderView()
        view.found = found
        return view
    }

    func updateNSView(_ view: WindowReaderView, context: Context) {
        view.found = found
    }
}

final class WindowReaderView: NSView {
    var found: (@MainActor (NSWindow) -> Void)?

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        Task { @MainActor [weak self] in
            guard let self, let window = self.window else { return }
            self.found?(window)
        }
    }
}
