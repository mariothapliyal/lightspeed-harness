import AppKit
import Foundation
import UniformTypeIdentifiers

// Jobs are the workspace's records: a job file imported as versions, and the pipeline results
// the hub records when it runs the engine. The hub reads the shop for the tool library. The app
// shows the hub's answer as it is and decides nothing.

/// The hub's answer for a job editor draft, or why it could not be asked.
enum JobEditorOutcome {
    case answer(JobEditorAnswer)
    case failed(Banner)
}

/// A shop record form the hub describes and the app draws with the job editor's views: a machine
/// setup, or material force data. Each is asked and declared as the shop.
enum ShopFormKind: Sendable, Equatable {
    case setup
    case forces

    /// The sheet's declare button icon.
    var systemImage: String {
        switch self {
        case .setup: "gearshape.2"
        case .forces: "scalemass"
        }
    }

    /// The busy words while the record is declared.
    var declaringText: String {
        switch self {
        case .setup: "Declaring the machine setup…"
        case .forces: "Declaring the material force data…"
        }
    }

    /// The hub's answer for a draft file, or for an empty draft when none is given.
    func ask(_ client: HarnessClient, _ file: URL?) throws -> Reply {
        switch self {
        case .setup: try client.jobSetupForm(file)
        case .forces: try client.jobMaterialForm(file)
        }
    }

    /// Declares exactly the record the hub's answer for the draft file names.
    func declare(_ client: HarnessClient, _ file: URL) throws -> Reply {
        switch self {
        case .setup: try client.jobDeclareSetup(file)
        case .forces: try client.jobDeclareMaterialForces(file)
        }
    }
}

/// One engine run or recheck going now, with the token that stops it.
struct JobRun: Equatable {
    /// "run" or "recheck".
    let kind: String
    let started: Date
    let token: ProcessCancelToken

    static func == (lhs: JobRun, rhs: JobRun) -> Bool {
        lhs.kind == rhs.kind && lhs.started == rhs.started && lhs.token === rhs.token
    }
}

extension WorkspaceStore {
    /// Every job with the state the hub gives it.
    var jobsAnswer: JSON? {
        let tenant = tenant
        return hubInfo("jobs:\(tenant)") { try $0.jobList() }
    }

    /// One job version's declaration, versions and results; the latest version when none is named.
    func jobAnswer(_ job: String, version: String?) -> JSON? {
        let tenant = tenant
        return hubInfo("job:\(tenant):\(job):\(version ?? "latest")") { try $0.jobShow(job, version: version) }
    }

    /// One pipeline result, worded by the hub.
    func jobResultAnswer(_ result: String) -> JSON? {
        let tenant = tenant
        return hubInfo("job-result:\(tenant):\(result)") { try $0.jobResult(result) }
    }

    /// The setup sheet of one result, as the hub gives it: built now and marked "Not released: do not
    /// run" before release, the stored released sheet after.
    func jobSetupSheetAnswer(_ result: String) -> JSON? {
        let tenant = tenant
        return hubInfo("job-sheet:\(tenant):\(result)") { try $0.jobSetupSheet(result) }
    }

    /// The setup sheet to print or save, asked for now and never taken from the answer on screen: paper
    /// keeps what it said, and a tool may have been measured again since the screen was read. Nil when
    /// the hub refused or could not be asked; nothing is then printed, and the banner says why.
    func setupSheetForPaper(_ result: String) async -> PaperSheet? {
        let asked = Date()
        let reply: Reply? = await perform(Self.paperKey(result), "Reading the setup sheet…") {
            try $0.jobSetupSheet(result)
        }
        return reply.map { PaperSheet(sheet: JobSetupSheet(metadata: $0.metadata, findings: $0.findings), readAt: asked) }
    }

    /// True when the hub named nothing changed since the sheet's release, or the person, told what has,
    /// wants the paper all the same.
    func mayUse(_ paper: PaperSheet) -> Bool {
        guard let warning = paper.warning else { return true }
        let alert = NSAlert()
        alert.alertStyle = .critical
        alert.messageText = "This released sheet no longer matches the shop."
        alert.informativeText = warning + "\n\nThe page prints these lines under the release. Its other figures stay as released."
        // The first button is the one Return presses, so it is the one that makes no paper.
        alert.addButton(withTitle: "Not Now")
        alert.addButton(withTitle: "Go On Anyway").hasDestructiveAction = true
        return alert.runModal() == .alertSecondButtonReturn
    }

    nonisolated static func paperKey(_ result: String) -> String { "job-sheet:\(result)" }

    /// The planned toolpath of one result, as the hub reads it from the stored plan and manifest.
    func jobToolpathAnswer(_ result: String) -> JSON? {
        let tenant = tenant
        return hubInfo("job-toolpath:\(tenant):\(result)") { try $0.jobToolpath(result) }
    }

    /// The release gate of one result, condition by condition, with what the hub would accept now.
    func jobGateAnswer(_ result: String) -> JSON? {
        let tenant = tenant
        return hubInfo("job-gate:\(tenant):\(result)") { try $0.jobGate(result) }
    }

    /// The shop's stock and fixture records, with the hub's facts for their forms. Read as the shop.
    var jobShopRecordsAnswer: JSON? {
        let shop = shopTenant
        return hubInfo("job-shop-records:\(shop)") { try $0.with(tenant: shop).jobShopRecords() }
    }

    /// The shop's declared machine setups, in the hub's order, once the shop has answered.
    var machineSetups: [MachineSetupRow]? {
        guard let answer = jobShopRecordsAnswer, answer["ok"]?.bool == true else { return nil }
        return MachineSetupRow.list(answer["metadata"])
    }

    /// The shop's declared material force data, in the hub's order, once the shop has answered.
    var materialForces: [MaterialForcesRow]? {
        guard let answer = jobShopRecordsAnswer, answer["ok"]?.bool == true else { return nil }
        return MaterialForcesRow.list(answer["metadata"])
    }

    /// The hub's words for a shop with no force data, from the shop records read.
    var noForcesText: String? {
        jobShopRecordsAnswer?["metadata"]?["no_forces_text"]?.string
    }

    /// The hub's words for a machine with no setup, from the shop records read.
    var noSetupText: String? {
        jobShopRecordsAnswer?["metadata"]?["no_setup_text"]?.string
    }

    /// The hub's facts for the stock and fixture forms, once the shop has answered.
    var jobRecordFormFacts: JobRecordFormFacts? {
        guard let answer = jobShopRecordsAnswer, answer["ok"]?.bool == true else { return nil }
        return JobRecordFormFacts(json: answer["metadata"]?["forms"])
    }

    // MARK: The named person's acts and the shop's records

    /// Runs one job record command. The banner carries the hub's summary and findings; a refusal
    /// stays in the sheet that sent it, word for word.
    private func jobRecord(_ message: String, as identity: HarnessClient? = nil,
                           _ work: @escaping @Sendable (HarnessClient) throws -> Reply) async -> Bool {
        let reply: Reply? = await perform("job-record", message, as: identity, work)
        guard let reply else { return false }
        banner = Banner(reply: reply)
        return true
    }

    func acceptJobFinding(result: String, finding: String, reason: String) async -> Bool {
        await jobRecord("Accepting the finding…") { try $0.jobAcceptFinding(result, finding: finding, reason: reason) }
    }

    func approveJob(result: String) async -> Bool {
        await jobRecord("Approving the result…") { try $0.jobApprove(result) }
    }

    func withdrawApproval(result: String, reason: String) async -> Bool {
        await jobRecord("Taking the approval back…") { try $0.jobWithdrawApproval(result, reason: reason) }
    }

    /// Stores the evidence file in the workspace, then records the step naming its digest, in this one action.
    func qualifyJob(result: String, step: Int, evidence: URL, note: String) async -> Bool {
        let note = note.trimmingCharacters(in: .whitespacesAndNewlines)
        return await jobRecord("Storing the evidence and recording qualification step \(step)…") {
            try $0.jobQualify(result, step: step, evidenceFile: evidence, note: note.isEmpty ? nil : note)
        }
    }

    /// Declares a blank in the shop from the form's specification, written to a file the hub reads.
    func declareStock(_ draft: StockDraft) async -> Bool {
        await declareRecord(draft.spec, name: "stock", "Declaring stock \(draft.id)…") { [id = SpecFields.trimmed(draft.id)] in
            try $0.jobDeclareStock(id, spec: $1)
        }
    }

    func declareFixture(_ draft: FixtureDraft) async -> Bool {
        await declareRecord(draft.spec, name: "fixture", "Declaring fixture \(draft.id)…") { [id = SpecFields.trimmed(draft.id)] in
            try $0.jobDeclareFixture(id, spec: $1)
        }
    }

    /// Every way this returns false leaves its own reason in `commandFailure`, so the sheet that sent
    /// it shows that reason and never an earlier command's refusal.
    private func declareRecord(_ spec: JSON?, name: String, _ message: String,
                               _ work: @escaping @Sendable (HarnessClient, URL) throws -> Reply) async -> Bool {
        guard let shopClient else {
            noteFailure(.missingHarness)
            return false
        }
        guard let spec else {
            noteFailure(Banner(kind: .failure, title: "Nothing was sent: the form is not complete."))
            return false
        }
        guard let file = writeDeclaration(spec, name: name) else { return false }
        defer { try? FileManager.default.removeItem(at: file) }
        return await jobRecord(message, as: shopClient) { try work($0, file) }
    }

    // MARK: Export

    private func exportKey(_ result: String) -> String { "\(workspaceKey)\n\(result)" }

    /// Whether an export of this result is running in the workspace shown.
    func isExporting(_ result: String) -> Bool { isBusy("job-export:\(exportKey(result))") }

    /// What the last export of this result answered in the workspace shown, if one was made.
    func jobExport(_ result: String) -> Banner? { jobExports[exportKey(result)] }

    /// Asks where to save the program, then asks the hub to export it there. The hub runs the gate
    /// again under its locks; `lsh` writes the file only when it passes, and reads it back. The app
    /// never writes or holds the program. A refusal is kept on the Gate tab in the hub's words.
    func exportJob(job: String, result: String) async {
        let panel = NSSavePanel()
        panel.message = "Choose where to write the released program. The hub runs the release gate again first; nothing is written unless it passes."
        panel.nameFieldStringValue = "\(job).nc"
        guard panel.runModal() == .OK, let file = panel.url else { return }
        await export(result, "Exporting \(job)…") { try $0.jobExport(result, to: file) }
    }

    /// Asks where to save the program for the machine's next qualification step only, then asks the hub
    /// for it. Not a release: the suggested name, the file and the setup sheet each say what it is for.
    func saveStepProgram(job: String, result: String, step: Int) async {
        let panel = NSSavePanel()
        panel.message = step == 2
            ? "Choose where to write the program for a dry run only: no stock in the machine. It is not released for cutting parts."
            : "Choose where to write the program for a test cut only: soft test material. It is not released for cutting parts."
        panel.nameFieldStringValue = step == 2 ? "\(job)-DRY-RUN-ONLY.nc" : "\(job)-TEST-CUT-ONLY.nc"
        guard panel.runModal() == .OK, let file = panel.url else { return }
        await export(result, "Saving the program for step \(step) of \(job)…") {
            try $0.jobQualificationExport(result, step: step, to: file)
        }
    }

    private func export(_ result: String, _ message: String, _ work: @escaping @Sendable (HarnessClient) throws -> Reply) async {
        let key = exportKey(result)
        jobExports[key] = nil
        let reply: Reply? = await perform("job-export:\(key)", message, work)
        guard let reply else {
            // The refusal, as perform worded it from the hub's answer: summary, each failure, the hint.
            // The Gate tab shows it in full under Last export, so it is not repeated over the page.
            if let failure = commandFailure {
                jobExports[key] = failure
                if banner == failure { banner = nil }
            }
            return
        }
        let exported = JobExported(reply: reply)
        // The hub's summary and lsh's findings, word for word: lsh says what it wrote, what it read
        // back, and, when the file is not good, that it cleared it and to export again.
        let shown = Banner(kind: exported.fileGood ? .success : .failure, title: exported.summary,
                           detail: nil, findings: exported.findings)
        // Shown on the Gate tab under Last export, where the Export button is.
        jobExports[key] = shown
    }

    /// Asks for a job file and imports it. A new version of a job is imported the same way:
    /// the hub files it under the job id the file names.
    func importJob() async {
        let panel = NSOpenPanel()
        panel.message = "Choose a job file: a lightspeed-job-1 file or a bare job manifest, as JSON."
        panel.allowedContentTypes = [.json]
        guard panel.runModal() == .OK, let file = panel.url else { return }
        await importJob(file)
    }

    func importJob(_ file: URL) async {
        let reply: Reply? = await perform("jobs", "Importing \(file.lastPathComponent)…") { try $0.jobImport(file) }
        guard let reply else { return }
        if let job = reply.metadata["job"]?.string { route = .job(job) }
        banner = Banner(reply: reply)
    }

    // MARK: The job editor

    /// The hub's answer for a draft, or for an empty draft when none is given (a new job from
    /// nothing). Read off the main thread with no banner: the editor shows the answer itself. A
    /// failure to ask comes back in the words of the client or the hub. Cancelling the task that
    /// asks stops the `lsh` call, so a check overtaken by a newer one does not keep running.
    func jobEditorAnswer(_ draft: JobEditorDraft?) async -> JobEditorOutcome {
        await draftAnswer(client, draft) { try $0.jobDraft($1) }
    }

    /// Asks `call` for the hub's answer for a draft as `client`, with a cancel token of its own.
    /// The draft is written, and the answer read, off the main thread: a draft with many holes is
    /// large, and so is the hub's answer for it. Cancelling the task that asks stops the `lsh` call.
    private func draftAnswer(_ client: HarnessClient?, _ draft: JobEditorDraft?,
                             _ call: @escaping @Sendable (HarnessClient, URL?) throws -> Reply) async -> JobEditorOutcome {
        guard let client else {
            return .failed(.missingHarness)
        }
        let token = ProcessCancelToken()
        let own = client.withOwnCancelToken(token)
        return await withTaskCancellationHandler {
            await Task.detached {
                Self.outcome(Result { () throws -> Reply in
                    let file = try draft.map { try Self.writeDraftFile($0.json) }
                    defer { if let file { try? FileManager.default.removeItem(at: file) } }
                    return try call(own, file)
                })
            }.value
        } onCancel: {
            token.cancel()
        }
    }

    /// Writes the draft for one `lsh` call off the main thread and runs `body` with the file, which
    /// is removed after. A draft that cannot be written leaves its reason in `commandFailure`.
    private func withWrittenDraft(_ draft: JobEditorDraft, _ body: (URL) async -> Bool) async -> Bool {
        let written = await Task.detached { Result { try Self.writeDraftFile(draft.json) } }.value
        guard case .success(let file) = written else {
            if case .failure(let error) = written {
                noteFailure(Banner(kind: .failure, title: error.localizedDescription))
            }
            return false
        }
        defer { try? FileManager.default.removeItem(at: file) }
        return await body(file)
    }

    /// A draft filled from a stored job version, for its next version, with the hub's answer for it.
    func jobEditorAnswer(from job: String, version: String?) async -> JobEditorOutcome {
        guard let client else {
            return .failed(.missingHarness)
        }
        return await Task.detached { Self.outcome(Result { try client.jobDraftFrom(job, version: version) }) }.value
    }

    /// Records a draft through `lsh job draft --record`: only a draft the hub says is ready, and then
    /// exactly the job file it composed, through `job import` and its own checks. On success the
    /// job's page opens with the hub's summary; a refusal stays in the editor, word for word.
    func recordJobDraft(_ draft: JobEditorDraft) async -> Bool {
        guard client != nil else {
            noteFailure(.missingHarness)
            return false
        }
        return await withWrittenDraft(draft) { file in
            let reply: Reply? = await perform("jobs", "Recording the job…") { try $0.jobDraftRecord(file) }
            guard let reply else { return false }
            if let job = reply.metadata["job"]?.string { route = .job(job) }
            banner = Banner(reply: reply)
            return true
        }
    }

    /// Writes a draft file for one `lsh job draft` call, compact, off the main thread: a draft with
    /// many holes is large, and spaces would only make it larger.
    nonisolated private static func writeDraftFile(_ json: JSON) throws -> URL {
        do {
            return try writeRequestFile(json, name: "job-draft", encoder: JSONEncoder())
        } catch {
            throw DraftFileError()
        }
    }

    nonisolated private static func outcome(_ result: Result<Reply, Error>) -> JobEditorOutcome {
        switch result {
        case .success(let reply): .answer(JobEditorAnswer(reply: reply))
        case .failure(let error): .failed(Banner(error: error))
        }
    }

    // MARK: Machine setups and material force data

    /// The hub's answer for a setup or force data draft, or for an empty draft when none is given,
    /// asked as the shop. Read off the main thread with no banner: the sheet shows the answer itself.
    /// Cancelling the task that asks stops the `lsh` call.
    func shopFormAnswer(_ kind: ShopFormKind, _ draft: JobEditorDraft?) async -> JobEditorOutcome {
        await draftAnswer(shopClient, draft) { try kind.ask($0, $1) }
    }

    /// A setup draft filled from a declared setup, with the hub's answer for it.
    func setupFormAnswer(from setup: String) async -> JobEditorOutcome {
        guard let shopClient else {
            return .failed(.missingHarness)
        }
        return await Task.detached { Self.outcome(Result { try shopClient.jobSetupFormFrom(setup) }) }.value
    }

    /// Declares a setup through `lsh job setup-form --declare`, or force data through `lsh job
    /// material-form --declare`, as the shop: only a draft the hub says is ready, and then exactly the
    /// record it names, checked again. A refusal stays in the sheet, word for word.
    func declareShopForm(_ kind: ShopFormKind, _ draft: JobEditorDraft) async -> Bool {
        guard let shopClient else {
            noteFailure(.missingHarness)
            return false
        }
        return await withWrittenDraft(draft) { file in
            await jobRecord(kind.declaringText, as: shopClient) { try kind.declare($0, file) }
        }
    }

    /// Runs are kept per workspace: a job id names a job in one data folder and tenant only.
    private func runKey(_ job: String) -> String { "\(workspaceKey)\n\(job)" }

    /// The run or recheck of this job going now in the workspace shown, if any.
    func jobRun(_ job: String) -> JobRun? { jobRuns[runKey(job)] }

    func isRunning(_ job: String) -> Bool { jobRun(job) != nil }

    /// Runs the pipeline on a job version. The run gets a client of its own with its own cancel
    /// token, so Stop ends this run and nothing else.
    func runJob(_ job: String, version: String?) async {
        await engineCall(job, kind: "run", message: "Running \(job)…") { try $0.jobRun(job, version: version) }
    }

    /// Runs the engine again on a result's stored manifest and records whether every digest agreed.
    func recheckJob(_ job: String, result: String) async {
        await engineCall(job, kind: "recheck", message: "Rechecking a result of \(job)…") { try $0.jobRecheck(result) }
    }

    func stopJob(_ job: String) {
        jobRun(job)?.token.cancel()
    }

    private func engineCall(_ job: String, kind: String, message: String,
                            _ work: @escaping @Sendable (HarnessClient) throws -> Reply) async {
        let key = runKey(job)
        let workspace = workspaceKey
        let runTenant = tenant
        guard let client, jobRuns[key] == nil else { return }
        let token = ProcessCancelToken()
        jobRuns[key] = JobRun(kind: kind, started: Date(), token: token)
        defer { jobRuns[key] = nil }
        let reply: Reply? = await perform("job-run:\(key)", message, as: client.withOwnCancelToken(token), work)
        if workspaceKey != workspace {
            // The person moved to another workspace while it ran: say which workspace it was in.
            banner = Banner(kind: .info, title: "The \(kind) of job \(job) in workspace \(runTenant) ended.",
                            detail: reply?.summary ?? "It was stopped or refused. Open workspace \(runTenant) to see what the hub holds.")
            return
        }
        if let reply {
            banner = Banner(reply: reply, passed: reply.checkPassed)
        } else if token.isCancelled {
            banner = Banner(kind: .info, title: kind == "run" ? "Stopped the run of \(job)." : "Stopped the recheck.",
                            detail: "The hub records a run only when it finishes. The page shows what it holds now.")
        }
    }
}

/// The draft could not be written for the hub to read.
private struct DraftFileError: LocalizedError {
    var errorDescription: String? { "Could not write the draft for the hub to read." }
}
