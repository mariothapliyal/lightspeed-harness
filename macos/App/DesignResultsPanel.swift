import SwiftUI

struct DesignResultsPanel: View {
    @EnvironmentObject private var store: WorkspaceStore
    let results: DesignResults?
    let actionsDisabled: Bool
    let preview: (DesignProposal) -> Void
    let adopt: (DesignProposal) -> Void
    let decline: (DesignProposal) -> Void
    let agentPins: [DesignRequestDraft.Pin]
    let sendPrompt: (DesignAgentDraft, DesignAgentRunner?, Bool) -> Void
    let connectClaude: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: 3) {
                Text("Design results").font(Typeface.headline).foregroundStyle(Palette.text)
                Text("Last saved or opened in this tab").font(Typeface.caption).foregroundStyle(Palette.secondary)
            }
            .padding(14)
            Divider()
            DesignAgentPromptBar(pins: agentPins, actionsDisabled: actionsDisabled, send: sendPrompt,
                                 connectClaude: connectClaude)
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    VStack(alignment: .leading, spacing: 8) {
                        Text("Proposal inbox").font(Typeface.ui(12, .semibold)).foregroundStyle(Palette.text)
                        if let error = store.designSyncError {
                            AlertRow(text: "Live design updates could not sync: \(error)", tone: .warning)
                        }
                        if store.designProposals.isEmpty {
                            Text("No open proposals.").font(Typeface.caption).foregroundStyle(Palette.secondary)
                        }
                        ForEach(store.designProposals) { proposal in
                            DesignProposalCard(proposal: proposal, actionsDisabled: actionsDisabled,
                                               preview: { preview(proposal) }, adopt: { adopt(proposal) },
                                               decline: { decline(proposal) })
                        }
                    }
                    Divided()
                    openRequests
                    Divided()
                    if let results, !results.bodies.isEmpty {
                        if !results.findings.isEmpty {
                            Panel("Submission findings") {
                                RecordedFindings(findings: results.findings, tone: .warning)
                            }
                        }
                        ForEach(results.bodies) { body in
                            DesignBodyResults(bodyResult: body)
                        }
                    } else {
                        Text("No results yet. Save a design or open a design revision.")
                            .font(Typeface.caption).foregroundStyle(Palette.secondary)
                    }
                }
                .padding(12)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .background(Palette.well)
    }

    private var openRequests: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Open requests").font(Typeface.ui(12, .semibold)).foregroundStyle(Palette.text)
            if store.designRequests.isEmpty {
                Text("No open requests.").font(Typeface.caption).foregroundStyle(Palette.secondary)
            }
            ForEach(store.designRequests) { request in
                let part = store.state.part(request.part)
                let number = part?.revisions.firstIndex(of: request.revision).map { $0 + 1 }
                let pin = number.map { "Rev \($0) · " } ?? ""
                let key = "design-request-dismiss-\(request.id)"
                Panel(part?.name ?? request.part,
                      subtitle: "\(pin)\(Format.short(request.revision)) · By \(request.author)") {
                    VStack(alignment: .leading, spacing: 8) {
                        Text(request.goal).font(Typeface.caption).foregroundStyle(Palette.text)
                            .fixedSize(horizontal: false, vertical: true)
                        if let target = request.target {
                            Text(target.summary).font(Typeface.caption).foregroundStyle(Palette.secondary)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        Button("Dismiss") {
                            Task {
                                _ = await store.perform(key, "Dismissing design request…", success: "Design request dismissed") {
                                    try $0.resolveDesignRequest(request.id, status: "dismissed")
                                }
                            }
                        }
                        .buttonStyle(.bordered).controlSize(.small).disabled(store.busy[key] != nil)
                    }
                }
            }
        }
    }
}

private struct DesignAgentPromptBar: View {
    @EnvironmentObject private var store: WorkspaceStore
    @AppStorage(SettingsKey.designAgentCommand) private var command = ""
    let pins: [DesignRequestDraft.Pin]
    let actionsDisabled: Bool
    let send: (DesignAgentDraft, DesignAgentRunner?, Bool) -> Void
    let connectClaude: () -> Void

    var body: some View {
        let draft = store.designAgentDraft
        let revisionAvailable = draft.revision.isEmpty || pins.contains { $0.id == draft.revision }
        VStack(alignment: .leading, spacing: 7) {
            if let pin = pins.first {
                Text("Ask a design agent").font(Typeface.ui(12, .semibold)).foregroundStyle(Palette.text)
                if pins.count > 1 || !revisionAvailable {
                    Picker("Saved part", selection: $store.designAgentDraft.revision) {
                        if !revisionAvailable {
                            Text("Previously selected revision is unavailable").tag(draft.revision)
                        }
                        Text("Selected body, or \(pin.name)").tag("")
                        ForEach(pins) { pin in
                            Text("\(pin.name) · Rev \(pin.number)").tag(pin.id)
                        }
                    }
                    .controlSize(.small)
                } else {
                    Text("\(pin.name) · Saved rev \(pin.number) · \(Format.short(pin.id))")
                        .font(Typeface.caption).foregroundStyle(Palette.secondary)
                }
                TextField("Describe what should change", text: $store.designAgentDraft.goal, axis: .vertical)
                    .lineLimit(1...3).textFieldStyle(.plain).fieldStyle()
                    .accessibilityLabel("Design agent goal")
                Toggle("Attach selection from saved geometry", isOn: $store.designAgentDraft.includeTarget)
                    .font(Typeface.caption).controlSize(.small)
                Button("Connect Claude Desktop", action: connectClaude)
                    .buttonStyle(.bordered).controlSize(.small)
                    .disabled(actionsDisabled || store.designAgentRunning)
                    .help("Configure this workspace once. Restart Claude Desktop only to load the connection.")
                HStack(spacing: 8) {
                    Button("Copy Claude prompt") { send(draft, nil, true) }
                    if let runner = try? DesignAgentRunner(command) {
                        Button("Run agent") { send(draft, runner, false) }
                            .buttonStyle(.borderedProminent)
                    }
                    Menu("More") {
                        Button("Copy MCP prompt & setup") { send(draft, nil, false) }
                    }
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                .disabled(actionsDisabled || store.designAgentRunning || draft.goalText.isEmpty || !revisionAvailable)
            }
            if let status = store.designAgentStatus {
                switch status {
                case .running(let message):
                    HStack(spacing: 7) {
                        ProgressView().controlSize(.small)
                        Text(message).font(Typeface.caption).foregroundStyle(Palette.secondary)
                        Spacer()
                        if store.designAgentCanCancel {
                            Button("Cancel", action: store.cancelDesignAgent).buttonStyle(.bordered).controlSize(.small)
                        }
                    }
                case .finished(let message):
                    Text(message).font(Typeface.caption).foregroundStyle(Palette.secondary)
                case .proposalReady(let id):
                    Text("Proposal ready · \(Format.short(id)). Review it in the inbox.")
                        .font(Typeface.caption).foregroundStyle(Palette.secondary)
                case .failed(let message):
                    AlertRow(text: message, tone: .warning)
                }
            }
        }
        .padding(pins.isEmpty && store.designAgentStatus == nil ? 0 : 12)
    }
}

private struct DesignProposalCard: View {
    @EnvironmentObject private var store: WorkspaceStore
    let proposal: DesignProposal
    let actionsDisabled: Bool
    let preview: () -> Void
    let adopt: () -> Void
    let decline: () -> Void

    var body: some View {
        let part = store.state.part(proposal.part)
        let stale = part?.revisions.last != proposal.base
        let baseNumber = part?.revisions.firstIndex(of: proposal.base).map { $0 + 1 }
        Panel(part?.name ?? proposal.part, subtitle: "By \(proposal.author) · Base \(baseNumber.map { "rev \($0)" } ?? Format.short(proposal.base))") {
            VStack(alignment: .leading, spacing: 8) {
                Text(proposal.rationale).font(Typeface.caption).foregroundStyle(Palette.text)
                    .fixedSize(horizontal: false, vertical: true)
                if stale { AlertRow(text: "Base is no longer current. This proposal cannot be adopted.", tone: .warning) }
                if let report = store.report(proposal.verification),
                   let verified = DesignProposalVerification(report, output: proposal.output) {
                    verification(verified)
                } else {
                    note("Hub verification report not available yet.")
                }
                HStack(spacing: 6) {
                    Button("Preview", action: preview)
                    Button("Adopt", action: adopt).disabled(stale)
                    Button("Decline", action: decline)
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                .disabled(actionsDisabled)
            }
        }
    }

    private func verification(_ verified: DesignProposalVerification) -> some View {
        VStack(alignment: .leading, spacing: 7) {
            if verified.geometryValid == true, verified.predictionsVerified == true {
                StatusPill(text: "HUB VERIFIED", tone: .positive)
                note("Geometry checked; any supplied predictions matched.")
            } else {
                note("Hub verification status unavailable.")
            }
            if verified.sandboxed == false {
                AlertRow(text: "The verification worker ran without a sandbox.", tone: .warning)
            }
            if let engine = verified.engine { note("Rebuilt with \(engine).") }
            if verified.replacesFeatureHistory {
                AlertRow(text: "This replaces the editable SolidCraft design. Its feature history is not carried over, and Design opens the result as STEP geometry.",
                         tone: .warning)
            }
            if let passed = verified.dfmPassed {
                note(passed ? "DFM: a capable profile was found." : "DFM: no capable profile was found.")
            }
            if let proposed = verified.proposed {
                if let volume = proposed.volume {
                    KeyValueRow(key: "Volume (mm³)", value: change(verified.base?.volume, to: volume), mono: false)
                }
                if let area = proposed.area {
                    KeyValueRow(key: "Area (mm²)", value: change(verified.base?.area, to: area), mono: false)
                }
                if let envelope = proposed.envelope {
                    let before = verified.base?.envelope?.map(Inspection.formatMeasurement).joined(separator: " × ")
                    let after = envelope.map(Inspection.formatMeasurement).joined(separator: " × ")
                    KeyValueRow(key: "Envelope (mm)", value: before.map { "\($0) → \(after)" } ?? after, mono: false)
                }
            }
            if verified.base == nil { note("Base measurements were not recorded for this comparison.") }
            if let cleared = verified.cleared, let added = verified.added {
                note(cleared.isEmpty ? "DFM warnings cleared: none." : "DFM warnings cleared")
                RecordedFindings(findings: cleared, tone: .neutral)
                note(added.isEmpty ? "DFM warnings added: none." : "DFM warnings added")
                RecordedFindings(findings: added, tone: .warning)
            } else {
                note("DFM warning comparison unavailable.")
                RecordedFindings(findings: verified.currentWarnings, tone: .warning)
            }
            if verified.prices.isEmpty {
                note("No comparable NZD estimate.")
            } else {
                ForEach(verified.prices) { tier in
                    note("\(tier.id.capitalized) estimate Δ: NZD \(signedMoney(tier.exGST)) ex GST · NZD \(signedMoney(tier.inclGST)) incl GST")
                }
            }
        }
    }

    private func change(_ before: Double?, to after: Double) -> String {
        let value = Inspection.formatMeasurement(after)
        return before.map { "\(Inspection.formatMeasurement($0)) → \(value)" } ?? value
    }

    private func signedMoney(_ cents: Int) -> String {
        (cents > 0 ? "+" : "") + Format.money(cents: cents)
    }

    private func note(_ text: String) -> some View {
        Text(text).font(Typeface.caption).foregroundStyle(Palette.secondary)
            .fixedSize(horizontal: false, vertical: true)
    }
}

private struct DesignBodyResults: View {
    let bodyResult: DesignResults.Body
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        if let revision = store.state.revisions[bodyResult.revision],
           let part = store.state.part(revision.part) {
            let verification = store.state.adoptedDesignVerification(for: revision.id) { store.report($0) }
            Panel(bodyResult.name, subtitle: "Revision \((part.revisions.firstIndex(of: revision.id) ?? 0) + 1) · \(Format.short(revision.id))") {
                VStack(alignment: .leading, spacing: 12) {
                    inspection(revision, verification: verification)
                    Divided()
                    manufacturability(revision, verification: verification)
                    Divided()
                    requirements(revision)
                    Divided()
                    quote(revision)
                    Divided()
                    products(revision)
                }
            }
        } else {
            Panel(bodyResult.name) { note("This revision is not available in the workspace.") }
        }
    }

    private func inspection(_ revision: RevisionRecord, verification: DesignProposalVerification?) -> some View {
        let evidence = store.state.latestEvidence("geometry.inspect", for: revision.id)
        let report = store.inspection(for: revision.id)
        return section("Measurements & findings", revision: revision, step: .inspect) {
            if let report {
                ReaderMeasurements(volume: report.volume.map { Format.mm($0) },
                                   area: report.area.map { Format.mm($0) }, envelope: report.size.map { Format.mm($0) })
            } else if evidence == nil, let measured = verification?.proposed {
                ReaderMeasurements(volume: measured.volume.map(Inspection.formatMeasurement),
                                   area: measured.area.map(Inspection.formatMeasurement),
                                   envelope: measured.envelope?.map(Inspection.formatMeasurement) ?? [])
                note("Measurements recorded during proposal verification.")
            } else {
                ReaderMeasurements(volume: bodyResult.volume, area: nil, envelope: bodyResult.envelope)
                note(evidence == nil ? "Inspection not run yet." : "Inspection report not available.")
            }
            let findings = bodyResult.inspectionFindings(evidence, report: report)
            if findings.isEmpty, report != nil { note("No inspection findings.") }
            RecordedFindings(findings: findings, tone: report?.valid == false || evidence?.passed == false ? .critical : .neutral)
        }
    }

    private func manufacturability(_ revision: RevisionRecord, verification: DesignProposalVerification?) -> some View {
        section("DFM", revision: revision, step: .manufacture) {
            if let evidence = store.state.latestEvidence("dfm.check", for: revision.id) {
                StatusPill(text: evidence.passed ? "MAKEABLE" : "BLOCKED", tone: evidence.passed ? .positive : .warning)
                if let report = store.dfm(for: revision.id) {
                    ForEach(report.profiles) { profile in
                        KeyValueRow(key: profile.id, value: profile.capable ? "Capable" : "Blocked", mono: false)
                        ForEach(profile.findings) { DFMFindingRow(finding: $0) }
                    }
                    RecordedFindings(findings: report.assumptions, tone: .neutral)
                } else {
                    RecordedFindings(findings: evidence.findings, tone: evidence.passed ? .neutral : .warning)
                }
            } else if let verification, let passed = verification.dfmPassed {
                StatusPill(text: passed ? "MAKEABLE" : "BLOCKED", tone: passed ? .positive : .warning)
                note("DFM recorded during proposal verification.")
                RecordedFindings(findings: verification.currentWarnings, tone: passed ? .neutral : .warning)
            } else {
                note("DFM not run yet.")
            }
        }
    }

    private func requirements(_ revision: RevisionRecord) -> some View {
        let requirements = store.state.requirements(for: revision.part)
        let questions = store.state.questions(for: revision.part).filter { $0.answer == nil }
        let outcomes = store.requirementOutcomes(for: revision.id)
        return section("PMI & open questions", revision: revision, step: .requirements) {
            if requirements.isEmpty { note("No requirements yet.") }
            ForEach(requirements) { requirement in
                RequirementReadout(requirement: requirement,
                                   outcome: outcomes.first { $0["requirement"]?.string == requirement.id })
            }
            if let evidence = store.state.latestEvidence("requirements.check", for: revision.id) {
                RecordedFindings(findings: evidence.findings, tone: evidence.passed ? .neutral : .warning)
            } else if !requirements.isEmpty {
                note("Requirements check not run yet.")
            }
            if questions.isEmpty { note("No open questions.") }
            ForEach(questions) { question in AlertRow(text: question.text, tone: .warning) }
        }
    }

    private func quote(_ revision: RevisionRecord) -> some View {
        section("Quote", revision: revision, step: .quote) {
            if let quote = store.state.quotes.first(where: { $0.revision == revision.id }) {
                QuoteCard(quote: quote, status: store.quoteStatus[quote.id], compact: true)
            } else {
                note("No quote requested yet.")
            }
        }
    }

    private func products(_ revision: RevisionRecord) -> some View {
        let model = store.state.products
        let products = model.revisions(containingPart: revision.id)
        return VStack(alignment: .leading, spacing: 6) {
            title("FieldCraft & product gates")
            if products.isEmpty {
                note("No product revision uses this part revision. No FieldCraft results or gate state.")
            }
            ForEach(products) { productRevision in
                if let product = model.product(productRevision.product) {
                    Button {
                        store.selectedRevision["product:\(product.id)"] = productRevision.id
                        store.route = .product(product.id)
                    } label: {
                        Label("\(product.name) · Rev \((product.revisions.firstIndex(of: productRevision.id) ?? 0) + 1)",
                              systemImage: "arrow.up.right")
                    }
                    .buttonStyle(GhostButtonStyle(compact: true))
                    ProductResultReadout(level: model.heldLevel(of: productRevision.id),
                                         structural: model.structuralResults.filter {
                                             $0.productRevision == productRevision.id && $0.partRevision == revision.id
                                         })
                }
            }
        }
    }

    private func section<Content: View>(_ name: String, revision: RevisionRecord, step: PartStep,
                                        @ViewBuilder content: () -> Content) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 4) {
                title(name)
                Spacer(minLength: 0)
                Button {
                    store.selectedRevision[revision.part] = revision.id
                    store.keptSteps[revision.id] = step
                    store.route = .part(revision.part)
                } label: {
                    Image(systemName: "arrow.up.right")
                }
                .buttonStyle(GhostButtonStyle(compact: true))
                .accessibilityLabel("Open \(step.title) on part revision")
                .help("Open \(step.title) on part revision")
            }
            content()
        }
    }

    private func title(_ text: String) -> some View {
        Text(text).font(Typeface.ui(12, .semibold)).foregroundStyle(Palette.text)
    }

    private func note(_ text: String) -> some View {
        Text(text).font(Typeface.caption).foregroundStyle(Palette.secondary)
            .fixedSize(horizontal: false, vertical: true)
    }
}
