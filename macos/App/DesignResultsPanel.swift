import SwiftUI

struct DesignResultsPanel: View {
    let results: DesignResults?

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: 3) {
                Text("Design results").font(Typeface.headline).foregroundStyle(Palette.text)
                Text("Last saved or opened in this tab").font(Typeface.caption).foregroundStyle(Palette.secondary)
            }
            .padding(14)
            Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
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
}

private struct DesignBodyResults: View {
    let bodyResult: DesignResults.Body
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        if let revision = store.state.revisions[bodyResult.revision],
           let part = store.state.part(revision.part) {
            Panel(bodyResult.name, subtitle: "Revision \((part.revisions.firstIndex(of: revision.id) ?? 0) + 1) · \(Format.short(revision.id))") {
                VStack(alignment: .leading, spacing: 12) {
                    inspection(revision)
                    Divided()
                    manufacturability(revision)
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

    private func inspection(_ revision: RevisionRecord) -> some View {
        let evidence = store.state.latestEvidence("geometry.inspect", for: revision.id)
        let report = store.inspection(for: revision.id)
        return section("Measurements & findings", revision: revision, step: .inspect) {
            if let report {
                ReaderMeasurements(volume: report.volume.map { Format.mm($0) },
                                   area: report.area.map { Format.mm($0) }, envelope: report.size.map { Format.mm($0) })
            } else {
                ReaderMeasurements(volume: bodyResult.volume, area: nil, envelope: bodyResult.envelope)
                note(evidence == nil ? "Inspection not run yet." : "Inspection report not available.")
            }
            let findings = bodyResult.inspectionFindings(evidence, report: report)
            if findings.isEmpty, report != nil { note("No inspection findings.") }
            RecordedFindings(findings: findings, tone: report?.valid == false || evidence?.passed == false ? .critical : .neutral)
        }
    }

    private func manufacturability(_ revision: RevisionRecord) -> some View {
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
                HStack {
                    QuoteStatusPill(status: store.quoteStatus[quote.id])
                    DigestLabel(digest: quote.id)
                }
                if let total = quote.price?.total {
                    note("\(Amount.dollars(total.exGST)) ex GST · \(Amount.dollars(total.inclGST)) incl GST")
                }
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
