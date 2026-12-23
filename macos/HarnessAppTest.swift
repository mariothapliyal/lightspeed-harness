import AppKit
import CryptoKit
import Foundation
import SwiftUI

/// The parts of the smoke test that need the app itself: its store, its views and its updater. They
/// run only on a Mac, by `scripts/test_mac_app.sh`. The rest, in HarnessSmokeTest.swift, needs only
/// the client and the models, and runs on Linux too, by `scripts/check_swift.sh`.
extension HarnessSmokeTest {
    /// A refusal is drawn in full: each finding, and as many lines as "what to do next" needs.
    @MainActor static func refusalRules() {
        let hint = "Run inspect_geometry with the exact model as the primary file, and fix any inspection failures."
        let refused = Banner(refused: .object(["ok": .bool(false), "summary": .string("Refused."), "hint": .string(hint),
                                               "findings": .array([.string("The first condition."), .string("The second.")])]))
        precondition(refused.title == "Refused." && refused.detail == hint && refused.findings == ["The first condition.", "The second."],
                     "A refused answer keeps everything the hub said")
        precondition(Banner(refused: .object(["summary": .string("Refused."), "hint": .string("")])).detail == nil, "No hint is no line")
        func height(_ view: some View) -> CGFloat { NSHostingView(rootView: view.frame(width: 240)).fittingSize.height }
        let short = height(AlertRow(text: "Refused.", detail: "Try again.")), long = height(AlertRow(text: "Refused.", detail: hint))
        precondition(long > short + 20, "A long hint wraps rather than being cut: \(short) and \(long) points")
        let sheet = height(SheetFailure(banner: refused))
        precondition(sheet > long + 20, "A sheet shows each finding too: \(sheet) and \(long) points")
    }

    /// What leaving would lose, step by step: the app asks exactly when there is a line.
    @MainActor static func openWorkRules() throws {
        precondition(OpenWork.Step.allCases.allSatisfy { OpenWork().lost(by: $0).isEmpty }, "With nothing open, nobody is asked")
        func asked(_ work: OpenWork) -> [OpenWork.Step] { OpenWork.Step.allCases.filter { !work.lost(by: $0).isEmpty } }
        precondition(asked(OpenWork(unsavedDesigns: 1)) == [.quit, .update, .workspace], "A page or theme change keeps the designs")
        precondition(asked(OpenWork(formOpen: true)) == OpenWork.Step.allCases, "Every step closes an open form")
        precondition(asked(OpenWork(commands: ["Importing plate.step…"])) == [.quit, .update],
                     "A command goes on behind another page or workspace")
        precondition(asked(OpenWork(agentRunning: true)) == [.quit, .update, .workspace], "Another workspace stops the design agent")
        let all = OpenWork(unsavedDesigns: 2, formOpen: true, commands: ["Importing plate.step…"], agentRunning: true)
        precondition(all.lost(by: .quit) == [
            "A form is open. What you typed in it is not saved.",
            "2 designs have changes that are not saved to the harness.",
            "A design agent is still running. Its answer would not be shown.",
            "Still running: Importing plate.step… Leaving now can leave it half done."
        ], "Each thing that would be lost is named: \(all.lost(by: .quit))")

        let editor = try JSON.parse(Data(#"""
        {"active_document_id": "a", "start_page": false, "documents": [
            {"document_id": "a", "dirty": true}, {"document_id": "b", "dirty": false}, {"document_id": "preview", "dirty": true}
        ]}
        """#.utf8))
        precondition(SolidCraftDocuments(editor)?.unsaved(besides: ["preview"]) == 1,
                     "An edited design is unsaved; a proposal's preview is not")

        let store = WorkspaceStore()
        precondition(store.openWork == OpenWork(), "A store with nothing open says so")
        store.open(.jobs)
        precondition(store.route == .jobs, "A menu command goes to its page when nothing would be lost")
    }

    @MainActor static func designAgentDraftRules() {
        let store = WorkspaceStore()
        store.route = .design
        precondition(store.designAutoApply == nil, "Automatic adoption must be off unless a person opts in")
        let draft = DesignAgentDraft(goal: "Thicken this wall to 2 mm", revision: "chosen-revision", includeTarget: false)
        store.designAgentDraft = draft
        store.toggleDesignFullScreen()
        precondition(store.designFullScreen && store.designAgentDraft == draft)
        store.toggleDesignFullScreen()
        precondition(!store.designFullScreen && store.designAgentDraft == draft,
                     "Leaving Design Full Screen must restore the unsent prompt, part and selection choice")
    }

    /// Runs a call that the hub must refuse and gives the refusal's summary. Any other error goes on up.
    static func updaterRules(app: URL, root: URL) throws {
        guard let installed = MacReleaseVersion("0.9.2"), let newer = MacReleaseVersion("0.10.0") else {
            preconditionFailure("Numbered versions must parse")
        }
        precondition(newer > installed && MacReleaseVersion("0.10.0-rc.1") == nil && MacReleaseVersion("+0.10.0") == nil)
        let tag = MacUpdate.releases.appendingPathComponent("tag/v\(newer)")
        let available = try MacUpdate.release(at: tag, newerThan: installed)
        let unchanged = try MacUpdate.release(at: tag, newerThan: newer)
        let noReleases = try MacUpdate.release(at: MacUpdate.releases, newerThan: installed)
        precondition(available == newer && unchanged == nil && noReleases == nil)
        do {
            _ = try MacUpdate.release(at: URL(string: "https://example.org/tag/v0.10.0")!, newerThan: installed)
            preconditionFailure("An unrelated redirect must not identify a release")
        } catch MacUpdateError.invalidRelease {}

        let fm = FileManager.default
        let stage = root.appendingPathComponent("test-update", isDirectory: true)
        let source = stage.appendingPathComponent(MacUpdate.appName, isDirectory: true)
        try fm.createDirectory(at: stage, withIntermediateDirectories: false)
        try fm.copyItem(at: app, to: source)
        let plist = source.appendingPathComponent("Contents/Info.plist")
        let info = try PropertyListSerialization.propertyList(from: Data(contentsOf: plist), format: nil)
        guard var properties = info as? [String: Any] else { preconditionFailure("App plist is not a dictionary") }
        properties["CFBundleShortVersionString"] = newer.description
        properties["LightspeedReleaseBuild"] = true
        try PropertyListSerialization.data(fromPropertyList: properties, format: .xml, options: 0).write(to: plist)
        let signed = try MacUpdate.run("/usr/bin/codesign", ["--force", "--sign", "-", source.path])
        precondition(signed, "Signing the packaged update fixture should succeed")
        let zip = stage.appendingPathComponent(MacUpdate.archiveName)
        let zipped = try MacUpdate.run("/usr/bin/ditto", ["-c", "-k", "--keepParent", source.path, zip.path])
        precondition(zipped, "Archiving the packaged update fixture should succeed")
        let checksum = stage.appendingPathComponent(MacUpdate.archiveName + ".sha256")
        try "\(String(repeating: "0", count: 64))  \(MacUpdate.archiveName)\n".write(to: checksum, atomically: true, encoding: .utf8)
        do {
            _ = try MacUpdate.unpack(zip, checksum: checksum, in: stage, version: newer)
            preconditionFailure("A mismatched release checksum must be refused before unpacking")
        } catch MacUpdateError.checksumMismatch {}
        let digest = SHA256.hash(data: try Data(contentsOf: zip)).map { String(format: "%02x", $0) }.joined()
        try "\(digest)  \(MacUpdate.archiveName)\n".write(to: checksum, atomically: true, encoding: .utf8)
        let candidate = try MacUpdate.unpack(zip, checksum: checksum, in: stage, version: newer)
        let installedCopy = root.appendingPathComponent("Renamed Lightspeed.app", isDirectory: true)
        try fm.copyItem(at: app, to: installedCopy)
        let marker = installedCopy.appendingPathComponent("old-app")
        try Data().write(to: marker)
        do {
            try MacUpdate.install(candidate, over: installedCopy) { _ in throw CocoaError(.executableNotLoadable) }
            preconditionFailure("A failed relaunch must report the error")
        } catch let error as CocoaError where error.code == .executableNotLoadable {}
        precondition(fm.fileExists(atPath: marker.path), "A failed relaunch must restore the old app")
        try MacUpdate.install(candidate, over: installedCopy) { path in
            precondition(path == installedCopy, "Relaunch uses the user's existing app path")
            precondition(!fm.fileExists(atPath: marker.path), "The new bundle must be in place before relaunch")
        }
        precondition(fm.fileExists(atPath: candidate.appendingPathComponent("old-app").path))
        print("Mac updater: validated release selection, checksum, bundle, atomic replacement and relaunch rollback.")
    }

    /// Drives the app's workspace path: shop declarations, a part, its checks and a quote.
    /// Runs the main loop until `done` holds, so that the store's own tasks run. False after 20 seconds.
    @MainActor static func settles(_ done: () -> Bool) -> Bool {
        let limit = Date().addingTimeInterval(20)
        while !done() {
            guard Date() < limit else { return false }
            _ = RunLoop.main.run(mode: .default, before: Date().addingTimeInterval(0.05))
        }
        return true
    }

    /// What `work` gives, run on the main actor while the main loop turns; nil when it did not end in 20 seconds.
    @MainActor static func finishes<T: Sendable>(_ work: @escaping @MainActor () async -> T) -> T? {
        let box = MainBox<T>()
        Task { box.value = await work() }
        return settles { box.value != nil } ? box.value : nil
    }

    /// The store the windows read, opened on the client's workspace as `tester`. The settings hold for
    /// this process only: nothing is written to the Mac's preferences.
    @MainActor static func openStore(_ client: HarnessClient) throws -> WorkspaceStore {
        UserDefaults.standard.register(defaults: [
            SettingsKey.dataRoot: client.root.path, SettingsKey.tenant: client.tenant, SettingsKey.shop: client.shop ?? Defaults.shop,
            SettingsKey.actor: "tester"
        ])
        let store = WorkspaceStore(executable: client.executable)
        Task { await store.start() }
        guard settles({ store.loaded && store.readError == nil && store.shopReadError == nil }) else {
            throw HarnessError.message("The store did not open: \(store.readError ?? store.shopReadError ?? "it did not finish loading")")
        }
        return store
    }

    /// The store over a real workspace that somebody else writes to while it is open.
    @MainActor static func storeFlow(app: URL, root: URL, step: URL) throws {
        let data = root.appendingPathComponent("Store data")
        let lsh = app.appendingPathComponent("Contents/MacOS/lsh")
        let other = HarnessClient(executable: lsh, root: data, tenant: "workspace", actor: "agent", shop: "shop")
        let shop = other.with(tenant: "shop", actor: "staff")
        func heads() -> LogHeads { LogHeads.read(workspace: other.logURL, shop: shop.logURL) }
        precondition(heads() == LogHeads(), "Before anyone has written, neither log has a head")
        try other.createPart("plate", name: "Plate")
        let created = heads()
        let first = WorkspaceState(json: try other.state())
        precondition(created.workspace?.seq == first.seq && first.seq > 0 && created.shop == nil,
                     "A log's head names the newest entry the hub committed")

        // The store's own `lsh` calls are noted, so that how many it makes can be counted.
        let calls = root.appendingPathComponent("store-calls.txt")
        let noting = root.appendingPathComponent("noting-lsh")
        try "#!/bin/sh\necho \"$*\" >> '\(calls.path)'\nexec '\(lsh.path)' \"$@\"\n".write(to: noting, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: noting.path)
        let store = try openStore(HarnessClient(executable: noting, root: data, tenant: other.tenant, actor: other.actor, shop: other.shop))
        precondition(store.state.part("plate") != nil, "The store reads the workspace it is opened on")

        let file = try other.addArtifact(step, mediaType: "model/step")
        let revision = try other.createRevision(part: "plate", artifacts: ["geometry": file], material: "6061-T6", quantity: 4)
        _ = try other.inspect(revision)
        // An inspection is not a design change, so the change feed alone would not show it.
        let sawInspection = settles { store.state.latestEvidence("geometry.inspect", for: revision)?.passed == true }
        precondition(sawInspection, "What somebody else records in the workspace must show while the app stays in front")

        let profile = MachineProfile(name: "example-mill", travel_mm: [300, 200, 150], materials: ["6061-T6"],
                                     tools: [.init(diameter_mm: 20, reach_mm: 15)])
        let profileFile = root.appendingPathComponent("store-profile.json")
        try JSONEncoder().encode(profile).write(to: profileFile)
        _ = try shop.declareMachineProfile(profileFile)
        let sawMachine = settles { store.profiles.map(\.name) == ["example-mill"] }
        precondition(sawMachine, "What somebody else declares in the shop must show while the app stays in front")

        // A revision left open while somebody else declares the machine again does not undo theirs.
        var mine = ProfileDraft(profile: profile, digest: store.shopState.machineProfiles[profile.name])
        mine.z = "160"
        guard let revised = mine.profile else { preconditionFailure("The revised machine is complete: \(mine.problems)") }
        let basis = mine.basedOn
        var taller = profile
        taller.travel_mm = [300, 200, 120]
        try JSONEncoder().encode(taller).write(to: profileFile)
        _ = try shop.declareMachineProfile(profileFile)
        let theirs = WorkspaceState(json: try shop.state()).machineProfiles[profile.name]
        let stale = finishes { await store.declare(profile: revised, basedOn: basis) }
        precondition(stale == false && store.failureBanner?.title == "Machine example-mill was declared again while this form was open.",
                     "A declaration that began from an older one is not sent: \(store.failureBanner?.title ?? "no refusal")")
        let again = finishes { await store.declare(profile: revised, basedOn: nil) }
        precondition(again == false && store.failureBanner?.title == "Machine example-mill is already declared.",
                     "A new machine does not silently replace one of the same name")
        let kept = WorkspaceState(json: try shop.state()).machineProfiles[profile.name]
        precondition(basis != nil && kept == theirs && kept != basis, "The shop still holds what the other person declared")
        let current = finishes { await store.declare(profile: revised, basedOn: theirs) }
        precondition(current == true && store.profiles.map(\.travel_mm) == [[300, 200, 160]], "Started from what is declared now, it is recorded")
        print("The store shows what others write to the workspace and the shop.")

        // A price book with lead times and an expedite service, which the app's form does not show.
        let book = try JSON.parse(Data(#"""
        {"materials": {"6061-T6": {"density_kg_m3": 2700, "price_per_kg_cents": 1200, "removal_rate_mm3_min": 8000}},
         "machine_rate_cents_per_hour": {"example-mill": 9500}, "setup_cents": 4500, "per_hole_minutes": 0.5,
         "stock_allowance_mm_per_side": 1.5, "gst_basis_points": 1500, "validity_days": 14,
         "lead_time": {"handling_business_days": 2, "available_hours_per_business_day": 8, "default_material_lead_days": 3,
                       "expedite": {"price_multiplier_basis_points": 13500, "handling_business_days": 1}}}
        """#.utf8))
        let bookFile = root.appendingPathComponent("store-book.json")
        try JSONEncoder().encode(book).write(to: bookFile)
        _ = try shop.declarePriceBook(bookFile)
        try staleCheckFlow(store: store, client: other, shop: shop, revision: revision, profile: taller, profileFile: profileFile, calls: calls)
    }

    /// How many of the noted `lsh` calls hold `word`, once the store has made none for a second.
    @MainActor static func callsWhenQuiet(_ calls: URL, _ word: String) throws -> Int {
        func lines() -> [Substring] { ((try? String(contentsOf: calls, encoding: .utf8)) ?? "").split(separator: "\n") }
        var count = lines().count
        var since = Date()
        let quiet = settles {
            let now = lines().count
            if now != count {
                count = now
                since = Date()
            }
            return Date().timeIntervalSince(since) > 1
        }
        guard quiet else { throw HarnessError.message("The store never stopped calling lsh.") }
        return lines().filter { $0.contains(word) }.count
    }

    /// Two quotes that differ in service and price, as the app shows them.
    @MainActor static func quoteFlow(store: WorkspaceStore, client: HarnessClient, revision: String, calls: URL) throws {
        _ = try client.requestQuote(revision, quantity: 4)
        _ = try client.command(["request-quote"], [.value("quantity", "4"), .value("service-tier", "expedite")], positionals: [revision])
        let priced = settles { store.state.quotes.count == 2 }
        let lead = store.state.quotes.compactMap(\.leadTime).sorted { $0.workingDays < $1.workingDays }
        precondition(priced && lead.map(\.tier) == ["expedite", "standard"] && lead[0].workingDays + 1 == lead[1].workingDays
                     && lead[0].text == "Expedite · \(lead[0].workingDays) working days from confirmation",
                     "A quote says which service it is for and the days it promises: \(lead)")
        precondition(LeadTime(nil) == nil && LeadTime(.null) == nil, "A book with no lead times gives a quote with none")

        // One process answers for every quote, and only when something may have changed one.
        let ids = store.state.quotes.map(\.id)
        let missing = String(repeating: "0", count: 64)
        let answered = try client.quoteAnswers(ids + [missing])
        precondition(answered.mapValues(\.standing) == [ids[0]: .valid, ids[1]: .valid]
                     && answered.values.allSatisfy { ($0.shipsAt ?? .distantPast) > Date() }, "One lsh answers for every quote, and none for one it does not hold: \(answered)")
        let valid = settles { ids.allSatisfy { store.quoteAnswers[$0]?.standing == .valid } }
        let reads = try callsWhenQuiet(calls, "serve-mcp")
        let single = try callsWhenQuiet(calls, "get-quote")
        precondition(valid && reads > 0 && single == 0, "The store never runs one lsh for each quote")
        _ = finishes { await store.refresh() }
        let readsAfter = try callsWhenQuiet(calls, "serve-mcp")
        precondition(readsAfter == reads, "With neither log moved, no status is asked for again")
    }

    /// A check is out of date once something it rested on has changed, though its evidence still says it passed.
    @MainActor static func staleCheckFlow(store: WorkspaceStore, client: HarnessClient, shop: HarnessClient, revision: String,
                                          profile: MachineProfile, profileFile: URL, calls: URL) throws {
        guard let record = store.state.revisions[revision],
              let hole = store.state.latestEvidence("geometry.inspect", for: revision)?.features.first,
              let bore = DimensionDraft(nominal: "20", upper: "0.05", lower: "0", unit: "mm").arguments,
              let wider = DimensionDraft(nominal: "20.5", upper: "0.1", lower: "0.1", unit: "mm").arguments else {
            preconditionFailure("The plate has an inspected hole")
        }
        let first = try client.addDimension(part: "plate", nominal: bore.nominal, upper: bore.upper, lower: bore.lower,
                                            measure: "diameter", feature: hole, said: "Bore 20 mm")
        _ = try client.confirmRequirement(first, feature: hole)
        _ = try client.checkRequirements(revision)
        _ = try client.checkDFM(revision)
        let checked = settles {
            store.requirementsReport(for: revision) != nil && store.dfm(for: revision) != nil
                && store.staleRequirements(record) == nil && store.staleManufacturability(record) == nil
        }
        precondition(checked, "Checks run a moment ago hold: \(store.staleRequirements(record) ?? "") \(store.staleManufacturability(record) ?? "")")
        try quoteFlow(store: store, client: client, revision: revision, calls: calls)

        let second = try client.addDimension(part: "plate", nominal: wider.nominal, upper: wider.upper, lower: wider.lower,
                                             measure: "diameter", feature: hole, said: "Bore 20.5 mm")
        _ = try client.confirmRequirement(second, feature: hole)
        let outdated = settles { store.staleRequirements(record) == "A requirement was added or confirmed after this check." }
        precondition(outdated && store.state.latestEvidence("requirements.check", for: revision)?.passed == true,
                     "A requirement confirmed since the check is not covered by its pass")
        let again = try client.checkRequirements(revision)
        let failed = settles { store.staleRequirements(record) == nil && store.state.latestEvidence("requirements.check", for: revision)?.passed == false }
        precondition(!again.checkPassed && failed, "Checked again, the revision does not meet it")

        try JSONEncoder().encode(profile).write(to: profileFile)
        _ = try shop.declareMachineProfile(profileFile)
        let moved = settles { store.staleManufacturability(record) == "The shop's machines or price book changed after this check." }
        precondition(moved && store.state.latestEvidence("dfm.check", for: revision)?.passed == true,
                     "A machine declared again since the check is not covered by its pass")
        let void = settles { store.quoteAnswers.count == 2 && store.quoteAnswers.values.allSatisfy { $0.standing == .void } }
        precondition(void, "A machine somebody else declares again voids the quotes on screen: \(store.quoteAnswers)")
        print("A check that something has overtaken says to check again.")
    }

    /// The setup sheet as the page prints it, from the hub's fields.
    @MainActor static func setupSheetPageRules() throws {
        let metadata = try JSON.parse(Data(#"""
        {"sheet": {"job": "job-1", "result": "r", "released": false, "release_text": "Not released: do not run", "fixtures": [
            {"record_id": "vise-jaw-front", "frame_text": "part coordinates", "min_text": "X -5 Y -12 Z -5 mm", "max_text": "X 45 Y -2 Z 6 mm",
             "contact_text": "May touch the stock",
             "converted": {"frame": "machine", "frame_text": "machine coordinates", "min_text": "X -65 Y -57 Z -35 mm", "max_text": "X -15 Y -47 Z -24 mm"},
             "converted_text": "In machine coordinates through the planned work offset: the bounds of its eight corners."},
            {"record_id": "table-stop", "frame_text": "machine coordinates", "min_text": "X 0 Y 0 Z 0 mm", "max_text": "X 5 Y 5 Z 5 mm",
             "contact_text": "Must not touch the stock", "converted": null, "converted_text": "Given in machine coordinates. Not converted."}
        ]}, "sheet_digest": "d"}
        """#.utf8))
        let sheet = JobSetupSheet(metadata: metadata)
        precondition(sheet.fixtures.map(\.convertedCorners) == [
            "In machine coordinates:\nX -65 Y -57 Z -35 mm\nto X -15 Y -47 Z -24 mm", "Given in machine coordinates. Not converted."
        ], "Converted corners name the frame the hub converted them to: \(sheet.fixtures.map(\.convertedCorners))")
        let page = SetupSheetDocument.text(sheet).string
        precondition(page.contains("In machine coordinates:\nX -65 Y -57 Z -35 mm") && !page.contains("work offset's frame"),
                     "The page never calls machine coordinates the work offset's own: \(page)")
        // A released page says beside the release what has changed since, and never calls its old figures of now.
        let released = JobSetupSheet(metadata: .object(["sheet": .object(["job": .string("job-1"), "released": .bool(true),
                                                                          "release_text": .string("Released then")])]),
                                     findings: ["Tool em10-a (T1) changed after the release: gauge length 74.01 mm now, 75.01 mm on this sheet."])
        let releasedPage = SetupSheetDocument.text(released).string
        let release = releasedPage.range(of: "Released then"), change = releasedPage.range(of: "gauge length 74.01 mm now")
        let firstRow = releasedPage.range(of: "JOB\n")
        precondition(release != nil && change != nil && firstRow != nil && release!.upperBound < change!.lowerBound
                     && change!.upperBound < firstRow!.lowerBound && releasedPage.contains("CHANGED SINCE THE RELEASE")
                     && releasedPage.contains("Measured at the release, status") && !releasedPage.contains("Measured now"),
                     "What changed since the release comes before any figure: \(releasedPage)")
    }

    /// A setup sheet goes to paper from an answer asked for then, with the time on it.
    @MainActor static func paperFlow(workspace: HarnessClient, result: String) throws {
        let store = try openStore(workspace)
        let shown = settles { store.jobSetupSheetAnswer(result)?["ok"]?.bool == true }
        precondition(shown, "The Setup sheet tab shows the hub's sheet")
        _ = try workspace.with(tenant: "shop").measureTool(
            "em10-a", ToolMeasureDraft(gauge: "75.05", diameter: "9.995", method: "presetter", instrument: "presetter PS-1"))
        let started = Date()
        guard let paper = finishes({ await store.setupSheetForPaper(result) }) ?? nil else {
            preconditionFailure("The sheet to print was not read")
        }
        precondition(paper.sheet.tools.first?.measuredNow.hasPrefix("75.05 mm") == true && paper.sheet.toolsChanged,
                     "A tool measured a moment ago is on the sheet that prints: \(paper.sheet.tools)")
        precondition(paper.readAt >= started && paper.readLine.contains(JobText.localTime(paper.readAt)),
                     "Each page says when the sheet was read: \(paper.readLine)")
        let missing = finishes { await store.setupSheetForPaper(String(repeating: "0", count: 64)) }
        precondition(missing == .some(nil) && store.failureBanner?.kind == .failure, "A sheet the hub refuses is not printed")
        print("The setup sheet to print is read from the hub then, and says when.")
    }
}
