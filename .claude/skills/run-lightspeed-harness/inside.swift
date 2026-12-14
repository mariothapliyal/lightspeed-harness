// Drives the test copy of the app from inside it. The driver loads it into the test copy only
// (DYLD_INSERT_LIBRARIES); the app itself has no such code. Mouse clicks posted from outside do
// not register, and with the screen locked screencapture reads no window of the app while a sheet
// is open (both tried 2026-12-15), so these do the same from inside: draw a window, click, choose
// in a pop-up, put the keyboard in a text field, scroll. SwiftUI shows no accessibility elements
// to the app itself while no assistive app asks for them, so buttons are found by where they are.
//
// On SIGUSR1 it reads the request file named by LSH_INSIDE_REQUEST: one line, a command and its
// argument, separated by a tab. It acts on the front window (the sheet in front, else the main
// window) and writes the request file again with its answer, starting "ok" or "error".
//
//   snap <path>          <path>.png of the main window, and <path>-sheet.png of a sheet in front
//   click <x>\t<y>       a click at that point of the front window, in points from its top left
//                        (half the pixels of its screenshot)
//   pick <n>\t<title>    chooses the item starting with <title> in pop-up <n> (from 1, in the order
//                        `controls` lists them)
//   focus <n>            puts the keyboard in text field <n> and scrolls it into view
//   scroll <fraction>    scrolls the front window's largest scroll view, 0 top to 1 bottom
//   controls             lists the pop-ups and text fields with their numbers and values
import AppKit

private var source: DispatchSourceSignal?

private func png(_ window: NSWindow) -> Data? {
    guard let view = window.contentView?.superview ?? window.contentView else { return nil }
    let bounds = view.bounds
    guard let rep = view.bitmapImageRepForCachingDisplay(in: bounds) else { return nil }
    view.cacheDisplay(in: bounds, to: rep)
    return rep.representation(using: .png, properties: [:])
}

private var mainWindow: NSWindow? { NSApp.windows.first { $0.title == "Lightspeed Harness" && $0.isVisible } }

/// The window a person would act on: the sheet in front, else the main window.
private var frontWindow: NSWindow? {
    var window = mainWindow
    while let sheet = window?.attachedSheet { window = sheet }
    return window
}

/// The views of a kind under a view, in drawing order: top to bottom, then left to right.
private func views<T: NSView>(_ type: T.Type, in root: NSView) -> [T] {
    var found: [T] = []
    func walk(_ view: NSView) {
        if view.isHidden { return }
        if let hit = view as? T { found.append(hit) }
        view.subviews.forEach(walk)
    }
    walk(root)
    return found.sorted {
        let a = $0.convert($0.bounds, to: nil), b = $1.convert($1.bounds, to: nil)
        return abs(a.maxY - b.maxY) > 4 ? a.maxY > b.maxY : a.minX < b.minX
    }
}

private func popUps(_ window: NSWindow) -> [NSPopUpButton] {
    window.contentView.map { views(NSPopUpButton.self, in: $0) } ?? []
}

private func textFields(_ window: NSWindow) -> [NSTextField] {
    (window.contentView.map { views(NSTextField.self, in: $0) } ?? []).filter { $0.isEditable }
}

private func run(_ command: String, _ argument: String) -> String {
    guard let window = frontWindow, let main = mainWindow else { return "error no window" }
    switch command {
    case "snap":
        var sheet = main.attachedSheet
        while let next = sheet?.attachedSheet { sheet = next }
        var written: [String] = []
        for (shown, suffix) in [(main, ""), (sheet, "-sheet")] {
            guard let shown, let data = png(shown) else { continue }
            let path = argument + suffix + ".png"
            if (try? data.write(to: URL(fileURLWithPath: path))) != nil { written.append(path) }
        }
        return written.isEmpty ? "error nothing drawn" : "ok\n" + written.joined(separator: "\n")
    case "pick":
        let parts = argument.split(separator: "\t", maxSplits: 1).map(String.init)
        guard parts.count == 2, let index = Int(parts[0]) else { return "error pick needs <n>\\t<title>" }
        let all = popUps(window)
        guard index >= 1, index <= all.count else { return "error no pop-up \(index); there are \(all.count)" }
        let popUp = all[index - 1]
        guard let item = popUp.itemArray.first(where: { $0.title.hasPrefix(parts[1]) }) else {
            return "error pop-up \(index) has no item starting \(parts[1]): " + popUp.itemTitles.joined(separator: " | ")
        }
        // As a person's choice in the menu: the item's own action, which SwiftUI listens to.
        popUp.select(item)
        if let menu = popUp.menu { menu.performActionForItem(at: menu.index(of: item)) }
        return "ok \(index) is \(item.title)"
    case "focus":
        let all = textFields(window)
        guard let index = Int(argument), index >= 1, index <= all.count else { return "error no text field \(argument); there are \(all.count)" }
        let field = all[index - 1]
        field.scrollToVisible(field.bounds.insetBy(dx: 0, dy: -120))
        window.makeFirstResponder(field)
        return "ok \(index) has the keyboard"
    case "scroll":
        guard let fraction = Double(argument),
              let scroll = window.contentView.map({ views(NSScrollView.self, in: $0) })?
                .max(by: { $0.frame.height * $0.frame.width < $1.frame.height * $1.frame.width }),
              let document = scroll.documentView else { return "error nothing to scroll" }
        let room = max(document.frame.height - scroll.contentView.bounds.height, 0)
        let y = document.isFlipped ? room * fraction : room * (1 - fraction)
        scroll.contentView.scroll(to: NSPoint(x: 0, y: y))
        scroll.reflectScrolledClipView(scroll.contentView)
        return "ok scrolled to \(fraction)"
    case "click":
        let parts = argument.split(separator: "\t").compactMap { Double($0) }
        guard parts.count == 2 else { return "error click needs x and y" }
        // Points from the window's top left, as in its screenshot halved.
        let point = NSPoint(x: parts[0], y: window.frame.height - parts[1])
        for type in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
            guard let event = NSEvent.mouseEvent(with: type, location: point, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                                                 windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1,
                                                 pressure: type == .leftMouseDown ? 1 : 0) else { return "error no event" }
            NSApp.postEvent(event, atStart: false)
        }
        return "ok clicked \(parts[0]) \(parts[1])"
    case "controls":
        var lines = ["ok"]
        for (index, popUp) in popUps(window).enumerated() {
            lines.append("pop-up \(index + 1): \(popUp.titleOfSelectedItem ?? "") [\(popUp.itemTitles.joined(separator: " | "))]")
        }
        for (index, field) in textFields(window).enumerated() {
            lines.append("text field \(index + 1): \(field.stringValue)")
        }
        return lines.joined(separator: "\n")
    default:
        return "error unknown command \(command)"
    }
}

private func answer() {
    guard let request = ProcessInfo.processInfo.environment["LSH_INSIDE_REQUEST"],
          let line = try? String(contentsOfFile: request, encoding: .utf8).trimmingCharacters(in: .newlines),
          !line.isEmpty else { return }
    let parts = line.split(separator: "\t", maxSplits: 1).map(String.init)
    let reply = run(parts[0], parts.count > 1 ? parts[1] : "")
    try? (reply + "\n").write(toFile: request, atomically: true, encoding: .utf8)
}

@_cdecl("lsh_inside_init")
public func lshInsideInit() {
    signal(SIGUSR1, SIG_IGN)
    let signals = DispatchSource.makeSignalSource(signal: SIGUSR1, queue: .main)
    signals.setEventHandler { answer() }
    signals.resume()
    source = signals
}
