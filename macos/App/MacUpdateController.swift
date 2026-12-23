import AppKit
import SwiftUI

@MainActor
final class MacUpdateController: ObservableObject {
    @Published private(set) var checking = false
    @Published private(set) var installing = false
    /// Asked before the app restarts: it knows what is not finished.
    weak var delegate: HarnessAppDelegate?
    private var checkedOnLaunch = false

    func checkOnLaunch() async {
        guard !checkedOnLaunch else { return }
        checkedOnLaunch = true
        await check(manual: false)
    }

    func check(manual: Bool = true) async {
        guard !checking, !installing else { return }
        guard let installed = MacUpdate.installedVersion(of: .main) else {
            if manual { Self.show("Updates aren’t available for this build", MacUpdateError.noFeed.localizedDescription) }
            return
        }
        checking = true
        defer { checking = false }
        do {
            guard let release = try await MacUpdate.check(installed: installed) else {
                if manual { Self.show("No update available", "Lightspeed Harness \(installed) is installed.") }
                return
            }
            try Task.checkCancellation()
            let alert = NSAlert()
            alert.messageText = "Lightspeed Harness \(release) is available"
            alert.informativeText = "You’re using \(installed). Save any unfinished work before updating. Lightspeed will quit and reopen after the download."
            alert.addButton(withTitle: "Download and Restart")
            alert.addButton(withTitle: "Not Now")
            alert.buttons[1].keyEquivalent = "\u{1b}"
            guard alert.runModal() == .alertFirstButtonReturn else { return }
            await install(release)
        } catch {
            if manual { Self.show("Couldn’t check for updates", error.localizedDescription) }
        }
    }

    private func install(_ release: MacReleaseVersion) async {
        guard !stopIfDialogsAreOpen() else { return }
        installing = true
        defer { installing = false }
        let app = Bundle.main.bundleURL.resolvingSymlinksInPath()
        let preparation = Task { try await MacUpdate.prepare(release, replacing: app) }
        await showProgress(until: preparation)
        do {
            let candidate = try await preparation.value
            let stage = candidate.deletingLastPathComponent().deletingLastPathComponent()
            guard !stopIfDialogsAreOpen(discarding: stage) else { return }
            // Asked before the installer starts, since from then on it waits for this app to quit.
            guard delegate?.mayLeave(.update) ?? true else {
                try? FileManager.default.removeItem(at: stage)
                return
            }
            do {
                let installer = Process()
                installer.executableURL = app.appendingPathComponent("Contents/MacOS/LightspeedHarness")
                installer.arguments = [MacUpdateInstaller.argument, String(getpid()), app.path, stage.lastPathComponent]
                try installer.run()
            } catch {
                try? FileManager.default.removeItem(at: stage)
                throw error
            }
            delegate?.agreedToQuit = true
            NSApp.terminate(nil)
        } catch {
            Self.show("Couldn’t install the update", error.localizedDescription)
        }
    }

    private func stopIfDialogsAreOpen(discarding stage: URL? = nil) -> Bool {
        guard NSApp.windows.contains(where: { $0.attachedSheet != nil }) else { return false }
        if let stage { try? FileManager.default.removeItem(at: stage) }
        Self.show("Update wasn’t installed", "Save or close any open editors or dialogs, then check for updates again.")
        return true
    }

    private func showProgress(until preparation: Task<URL, any Error>) async {
        guard let window = NSApp.keyWindow ?? NSApp.mainWindow else { return }
        let content = HStack(spacing: 14) {
            ProgressView()
            VStack(alignment: .leading, spacing: 6) {
                Text("Preparing Lightspeed Harness update").font(.headline)
                Text("Keep Lightspeed open while it downloads and checks the update.")
            }
        }
        .padding(24)
        .fixedSize()
        let host = NSHostingController(rootView: content)
        let progress = NSPanel(contentViewController: host)
        progress.styleMask.remove(.closable)
        progress.setContentSize(host.view.fittingSize)
        await withCheckedContinuation { (dismissed: CheckedContinuation<Void, Never>) in
            window.beginSheet(progress) { _ in
                DispatchQueue.main.async { dismissed.resume() }
            }
            Task {
                _ = await preparation.result
                window.endSheet(progress)
            }
        }
    }

    fileprivate static func show(_ title: String, _ detail: String) {
        let alert = NSAlert()
        alert.messageText = title
        alert.informativeText = detail
        alert.runModal()
    }
}

@MainActor
enum MacUpdateInstaller {
    static let argument = "--install-lightspeed-update"

    static func run(_ arguments: [String]) {
        let prefix = ".lightspeed-update-"
        guard arguments.count == 3, let pid = Int32(arguments[0]), pid > 1,
              arguments[2].hasPrefix(prefix), UUID(uuidString: String(arguments[2].dropFirst(prefix.count))) != nil else {
            return
        }
        let app = URL(fileURLWithPath: arguments[1], isDirectory: true)
        guard app == Bundle.main.bundleURL.resolvingSymlinksInPath() else { return }
        let stage = app.deletingLastPathComponent().appendingPathComponent(arguments[2], isDirectory: true)
        let candidate = stage.appendingPathComponent("unpacked", isDirectory: true)
            .appendingPathComponent(MacUpdate.appName, isDirectory: true)
        var keepStage = false
        defer { if !keepStage { try? FileManager.default.removeItem(at: stage) } }
        do {
            let deadline = ContinuousClock.now + .seconds(30)
            while kill(pid, 0) == 0 {
                guard ContinuousClock.now < deadline else { throw MacUpdateError.quitTimedOut }
                Thread.sleep(forTimeInterval: 0.1)
            }
            try MacUpdate.install(candidate, over: app, relaunch: open)
        } catch {
            switch error {
            case MacUpdateError.rollbackFailed: keepStage = true
            case MacUpdateError.quitTimedOut: break
            default: try? open(app)
            }
            let application = NSApplication.shared
            application.setActivationPolicy(.accessory)
            application.activate(ignoringOtherApps: true)
            MacUpdateController.show("Couldn’t install the update", error.localizedDescription)
        }
    }

    private static func open(_ app: URL) throws {
        guard try MacUpdate.run("/usr/bin/open", ["-n", app.path]) else {
            throw CocoaError(.executableNotLoadable)
        }
    }
}
