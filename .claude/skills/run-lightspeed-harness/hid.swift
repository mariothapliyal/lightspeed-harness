// Sends keys to one process and finds its window. No Accessibility permission
// is needed: events are posted to the process id, so the app can stay in the
// background. Mouse clicks posted the same way did NOT register (tried
// 2026-12-15, with and without naming the window in the event), so there is
// no click command.
//
//   hid window <pid>                 -> "<window id> <x> <y> <width> <height>" in screen points
//   hid sheet <pid>                  -> the same for a sheet open on the main window, or nothing
//   hid key <pid> <keycode> [cmd] [shift] [opt]
//   hid type <pid> <text>
//
// With the screen locked no window counts as on screen, but screencapture -l still draws one,
// so the windows are read from the full list, front to back.
import CoreGraphics
import Foundation

struct Found { let id: Int; let rect: CGRect; let name: String }

/// The process's ordinary windows, front to back.
func windows(_ pid: pid_t) -> [Found] {
    let list = CGWindowListCopyWindowInfo([.optionAll, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] ?? []
    return list.compactMap { w in
        guard (w[kCGWindowOwnerPID as String] as? pid_t) == pid, (w[kCGWindowLayer as String] as? Int) == 0,
              ((w[kCGWindowAlpha as String] as? Double) ?? 0) > 0,
              let b = w[kCGWindowBounds as String] as? [String: Double], let id = w[kCGWindowNumber as String] as? Int
        else { return nil }
        let r = CGRect(x: b["X"] ?? 0, y: b["Y"] ?? 0, width: b["Width"] ?? 0, height: b["Height"] ?? 0)
        return Found(id: id, rect: r, name: w[kCGWindowName as String] as? String ?? "")
    }
}

/// The main window: the one with the app's title, else the largest. A 500 by 500 helper window
/// without a title is listed too, so the first window is not taken.
func mainWindow(_ all: [Found]) -> Found? {
    all.first { $0.name == "Lightspeed Harness" } ?? all.max { $0.rect.width * $0.rect.height < $1.rect.width * $1.rect.height }
}

/// A sheet is a window of its own, in front of the main window and inside its frame. The front one
/// is the one shown, as a sheet opened on a sheet covers it.
func sheet(_ all: [Found]) -> Found? {
    guard let main = mainWindow(all) else { return nil }
    return all.first { $0.id != main.id && $0.name.isEmpty && main.rect.insetBy(dx: -2, dy: -2).contains($0.rect) && $0.rect.width >= 200 }
}

func show(_ found: Found?) {
    guard let found else { return }
    print(found.id, Int(found.rect.minX), Int(found.rect.minY), Int(found.rect.width), Int(found.rect.height))
}

func fail(_ text: String) -> Never { FileHandle.standardError.write(Data((text + "\n").utf8)); exit(1) }

let a = CommandLine.arguments
guard a.count >= 3, let pid = pid_t(a[2]) else { fail("usage: hid window|key|type <pid> ...") }
let source = CGEventSource(stateID: .hidSystemState)

switch a[1] {
case "window":
    guard let found = mainWindow(windows(pid)) else { fail("no window") }
    show(found)
case "sheet":
    show(sheet(windows(pid)))
case "key":
    guard a.count >= 4, let code = UInt16(a[3]) else { fail("key needs a keycode") }
    var flags: CGEventFlags = []
    for word in a.dropFirst(4) {
        switch word { case "cmd": flags.insert(.maskCommand); case "shift": flags.insert(.maskShift); case "opt": flags.insert(.maskAlternate); default: fail("unknown modifier \(word)") }
    }
    for down in [true, false] {
        guard let e = CGEvent(keyboardEventSource: source, virtualKey: code, keyDown: down) else { fail("no event") }
        e.flags = flags
        e.postToPid(pid)
        usleep(50_000)
    }
case "type":
    guard a.count >= 4 else { fail("type needs text") }
    for unit in Array(a[3].utf16) {
        for down in [true, false] {
            guard let e = CGEvent(keyboardEventSource: source, virtualKey: 0, keyDown: down) else { fail("no event") }
            var u = unit
            e.keyboardSetUnicodeString(stringLength: 1, unicodeString: &u)
            e.postToPid(pid)
            usleep(15_000)
        }
    }
default:
    fail("unknown command \(a[1])")
}
