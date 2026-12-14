// Sends keys to one process and finds its window. No Accessibility permission
// is needed: events are posted to the process id, so the app can stay in the
// background. Mouse clicks posted the same way did NOT register (tried
// 2026-12-15, with and without naming the window in the event), so there is
// no click command.
//
//   hid window <pid>                 -> "<window id> <x> <y> <width> <height>" in screen points
//   hid key <pid> <keycode> [cmd] [shift] [opt]
//   hid type <pid> <text>
import CoreGraphics
import Foundation

func window(_ pid: pid_t) -> (Int, CGRect)? {
    let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] ?? []
    var best: (Int, CGRect)?
    for w in list where (w[kCGWindowOwnerPID as String] as? pid_t) == pid && (w[kCGWindowLayer as String] as? Int) == 0 {
        guard let b = w[kCGWindowBounds as String] as? [String: Double], let id = w[kCGWindowNumber as String] as? Int else { continue }
        let r = CGRect(x: b["X"] ?? 0, y: b["Y"] ?? 0, width: b["Width"] ?? 0, height: b["Height"] ?? 0)
        // Sheets are windows of their own, in front: the list is front to back, so the first is the one to act on.
        if best == nil { best = (id, r) }
    }
    return best
}

func fail(_ text: String) -> Never { FileHandle.standardError.write(Data((text + "\n").utf8)); exit(1) }

let a = CommandLine.arguments
guard a.count >= 3, let pid = pid_t(a[2]) else { fail("usage: hid window|key|type <pid> ...") }
let source = CGEventSource(stateID: .hidSystemState)

switch a[1] {
case "window":
    guard let (id, r) = window(pid) else { fail("no window") }
    print(id, Int(r.minX), Int(r.minY), Int(r.width), Int(r.height))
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
