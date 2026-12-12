import AppKit
import SwiftUI

// The sheets of a job's Run and Gate tabs. Each sends one hub command: a named person accepts a
// finding, approves a result or records a qualification step (with its evidence file stored first),
// and the shop declares the stock or a fixture the gate asks for. The app checks syntax only; every
// rule is the hub's, and a refusal stays in the sheet word for word.

/// One sheet of a job page, with what it acts on. Each opens only from an entry of the hub's `allowed`.
enum JobSheet: Identifiable {
    case accept(result: String, finding: JobFinding)
    case approve(result: String, manifest: String, program: String?)
    case qualify(result: String, step: Int, qualification: JobQualification)
    case declareStock(id: String)
    case declareFixture(id: String)

    var id: String {
        switch self {
        case .accept(let result, let finding): "accept:\(result):\(finding.id)"
        case .approve(let result, _, _): "approve:\(result)"
        case .qualify(let result, let step, _): "qualify:\(result):\(step)"
        case .declareStock(let id): "stock:\(id)"
        case .declareFixture(let id): "fixture:\(id)"
        }
    }
}

struct JobSheetView: View {
    let sheet: JobSheet
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        switch sheet {
        case .accept(let result, let finding): AcceptFindingSheet(result: result, finding: finding)
        case .approve(let result, let manifest, let program): ApproveSheet(result: result, manifest: manifest, program: program)
        case .qualify(let result, let step, let qualification): QualifySheet(result: result, step: step, qualification: qualification)
        case .declareStock(let id): DeclareStockSheet(draft: StockDraft(id: id, facts: store.jobRecordFormFacts))
        case .declareFixture(let id): DeclareFixtureSheet(draft: FixtureDraft(id: id, facts: store.jobRecordFormFacts))
        }
    }
}

/// The hub's refusal in full: its summary, each finding on its own line and what it says to do next.
struct JobRefusal: View {
    let banner: Banner

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: "xmark.octagon")
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(Palette.critical)
                .frame(width: 22, height: 22)
                .background(RoundedRectangle(cornerRadius: 6, style: .continuous).fill(Palette.critical.opacity(0.12)))
            VStack(alignment: .leading, spacing: 4) {
                Text(banner.title).font(Typeface.ui(12.5, .semibold)).foregroundStyle(Palette.text)
                ForEach(banner.findings, id: \.self) { finding in
                    Text(finding).font(Typeface.caption).foregroundStyle(Palette.text)
                }
                if let detail = banner.detail {
                    Text(detail).font(Typeface.caption).foregroundStyle(Palette.secondary)
                }
            }
            .fixedSize(horizontal: false, vertical: true)
            .textSelection(.enabled)
            Spacer(minLength: 0)
        }
    }
}

/// The foot of a job sheet: the refusal that kept it open, word for word, Cancel and the action.
private struct JobSheetActions: View {
    let title: String
    let systemImage: String
    var enabled = true
    let submit: () async -> Bool
    @EnvironmentObject private var store: WorkspaceStore
    @Environment(\.dismiss) private var dismiss
    @State private var sending = false
    @State private var failure: Banner?

    var body: some View {
        if let failure { JobRefusal(banner: failure) }
        HStack {
            Spacer()
            Button("Cancel") { dismiss() }.buttonStyle(GhostButtonStyle()).keyboardShortcut(.cancelAction)
            Button {
                Task {
                    sending = true
                    failure = nil
                    let done = await submit()
                    sending = false
                    if done { dismiss() } else { failure = store.failureBanner }
                }
            } label: {
                BusyLabel(title: title, systemImage: systemImage, busy: sending)
            }
            .buttonStyle(AccentButtonStyle())
            .keyboardShortcut(.defaultAction)
            .disabled(!enabled || sending)
        }
    }
}

/// A sheet's title, what it records and its fields.
private struct JobSheetFrame<Content: View>: View {
    let title: String
    let message: String
    var width: CGFloat = 540
    @ViewBuilder var content: () -> Content

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text(title).font(Typeface.title).foregroundStyle(Palette.text)
            Text(message).font(Typeface.caption).foregroundStyle(Palette.secondary).fixedSize(horizontal: false, vertical: true)
            content()
        }
        .padding(24)
        .frame(width: width)
        .background(Palette.card)
    }
}

/// A short text field with its label and an example that starts "e.g.", never a value already typed.
private struct JobField: View {
    let label: String
    let example: String
    @Binding var text: String
    var mono = false

    var body: some View {
        LabeledField(label: label) {
            TextField("e.g. \(example)", text: $text).textFieldStyle(.plain).fieldStyle()
                .font(mono ? Typeface.mono(12) : Typeface.ui(12.5))
        }
    }
}

/// A full digest on its own line under its label, so it is read whole and not broken mid-word.
private struct DigestRow: View {
    let label: String
    let digest: String

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(label).font(Typeface.caption).foregroundStyle(Palette.secondary)
            Text(digest).font(Typeface.mono(11)).foregroundStyle(Palette.text)
                .lineLimit(1).minimumScaleFactor(0.8).textSelection(.enabled)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// The person the hub will record, from Settings.
private struct ActingAs: View {
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        KeyValueRow(key: "Recorded as", value: "\(store.actor), in workspace \(store.tenant)")
    }
}

// MARK: - Accept finding

private struct AcceptFindingSheet: View {
    let result: String
    let finding: JobFinding
    @EnvironmentObject private var store: WorkspaceStore
    @State private var reason = ""

    var body: some View {
        JobSheetFrame(title: "Accept this finding",
                      message: "A named person accepts one blocking finding of this manifest, with a reason. The acceptance holds for this manifest only: a re-measured tool or a changed job gives a new manifest, and the finding must be accepted again.") {
            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 8) {
                    StatusPill(text: finding.severity.uppercased(), tone: .forSeverity(finding.severity))
                    Text(readable(finding.code)).font(Typeface.ui(12.5, .semibold)).foregroundStyle(Palette.text)
                    Spacer()
                    DigestLabel(digest: finding.id, length: 12)
                }
                if let detail = finding.detail {
                    Text(detail).font(Typeface.caption).foregroundStyle(Palette.text)
                        .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                }
            }
            .padding(12)
            .background(RoundedRectangle(cornerRadius: Metric.smallRadius, style: .continuous).fill(Palette.well))
            ActingAs()
            LabeledField(label: "Reason") {
                TextField("e.g. Light finishing pass; the spindle copes in trials", text: $reason, axis: .vertical)
                    .lineLimit(2...5).textFieldStyle(.plain).fieldStyle()
            }
            JobSheetActions(title: "Accept finding", systemImage: "checkmark",
                            enabled: !reason.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty) {
                await store.acceptJobFinding(result: result, finding: finding.id,
                                             reason: reason.trimmingCharacters(in: .whitespacesAndNewlines))
            }
        }
    }
}

// MARK: - Approve

private struct ApproveSheet: View {
    let result: String
    let manifest: String
    let program: String?
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        JobSheetFrame(title: "Approve this result for release",
                      message: "A named person approves this manifest and its program. The approval names both digests: a run on a changed manifest needs approving again. Approving releases nothing; the gate still decides at export.") {
            VStack(spacing: 8) {
                DigestRow(label: "Result", digest: result)
                DigestRow(label: "Manifest", digest: manifest)
                DigestRow(label: "Program", digest: program ?? "—")
                ActingAs()
            }
            .padding(12)
            .background(RoundedRectangle(cornerRadius: Metric.smallRadius, style: .continuous).fill(Palette.well))
            JobSheetActions(title: "Approve", systemImage: "checkmark.seal") {
                await store.approveJob(result: result)
            }
        }
    }
}

// MARK: - Qualification step

private struct QualifySheet: View {
    let result: String
    let step: Int
    let qualification: JobQualification
    @EnvironmentObject private var store: WorkspaceStore
    @State private var evidence: URL?
    @State private var note = ""

    var body: some View {
        let title = qualification.steps.first { $0.id == step }?.title
        JobSheetFrame(title: "Record qualification step \(step) of 4",
                      message: "\(title.map { "\($0). " } ?? "")A step is your statement, with a stored file that shows it was done. The hub checks only the order and that the file is stored, not what it shows.") {
            VStack(spacing: 8) {
                ForEach(qualification.key, id: \.label) { row in
                    if row.label == "Profile digest" {
                        DigestRow(label: row.label, digest: row.value)
                    } else {
                        KeyValueRow(key: row.label, value: row.value)
                    }
                }
                ActingAs()
            }
            .padding(12)
            .background(RoundedRectangle(cornerRadius: Metric.smallRadius, style: .continuous).fill(Palette.well))
            EvidenceChooser(file: $evidence, label: "Evidence file",
                            message: "Choose the file that shows this qualification step was done, such as a decoder report or a test cut record.")
            JobField(label: "Note · optional", example: "Air cut at 10% rapid, watched by hand", text: $note)
            Text("The evidence file is stored in this workspace first, then the step names its digest. If the hub refuses the step, the stored file stays and nothing else changes.")
                .font(Typeface.caption).foregroundStyle(Palette.tertiary).fixedSize(horizontal: false, vertical: true)
            JobSheetActions(title: "Record step \(step)", systemImage: "checkmark", enabled: evidence != nil) {
                guard let evidence else { return false }
                return await store.qualifyJob(result: result, step: step, evidence: evidence, note: note)
            }
        }
    }
}

// MARK: - Declare stock

private struct DeclareStockSheet: View {
    @State var draft: StockDraft
    @EnvironmentObject private var store: WorkspaceStore
    @State private var touched = false

    var body: some View {
        // The hub's shapes, read now: the shop records read may land after the sheet opened.
        let shown = withFacts
        JobSheetFrame(title: "Declare stock \(draft.id)",
                      message: "A blank in the shop, \(store.shopTenant), under the identifier the job names. Give what the shop holds: the gate compares its material and size with the job. A record is never changed; a different blank needs a new identifier in the job.",
                      width: 560) {
            HStack(alignment: .top, spacing: 12) {
                JobField(label: "Material", example: "6061-T6", text: $draft.material)
                LabeledField(label: "Shape") {
                    Picker("", selection: $draft.shape) {
                        Text("Choose…").tag("")
                        ForEach(shown.facts?.stockShapes ?? [], id: \.0) { Text($0.1).tag($0.0) }
                    }
                    .labelsHidden().fixedSize()
                }
            }
            if draft.shape == "box" {
                HStack(spacing: 12) {
                    JobField(label: "X · mm", example: "40", text: $draft.x, mono: true)
                    JobField(label: "Y · mm", example: "30", text: $draft.y, mono: true)
                    JobField(label: "Z · mm", example: "12", text: $draft.z, mono: true)
                }
            } else if draft.shape == "round_bar" {
                HStack(spacing: 12) {
                    JobField(label: "Diameter · mm", example: "25", text: $draft.diameter, mono: true)
                    JobField(label: "Length · mm", example: "60", text: $draft.length, mono: true)
                }
            }
            HStack(spacing: 12) {
                JobField(label: "Supplier · optional", example: "Metal merchant", text: $draft.supplier)
                JobField(label: "Note · optional", example: "Sawn to length", text: $draft.note)
            }
            if touched { Problems(problems: shown.problems) }
            JobSheetActions(title: "Declare stock", systemImage: "shippingbox", enabled: shown.spec != nil) {
                await store.declareStock(shown)
            }
        }
        .onChange(of: draft) { _ in touched = true }
    }

    private var withFacts: StockDraft {
        var shown = draft
        shown.facts = draft.facts ?? store.jobRecordFormFacts
        return shown
    }
}

// MARK: - Declare fixture

private struct DeclareFixtureSheet: View {
    @State var draft: FixtureDraft
    @EnvironmentObject private var store: WorkspaceStore
    @State private var touched = false

    var body: some View {
        // The hub's kinds, read now: the shop records read may land after the sheet opened.
        let shown = withFacts
        JobSheetFrame(title: "Declare fixture \(draft.id)",
                      message: "A piece of workholding in the shop, \(store.shopTenant), under the identifier the job names. A record is never changed; different workholding needs a new identifier in the job.") {
            LabeledField(label: "Kind") {
                Picker("", selection: $draft.kind) {
                    Text("Choose…").tag("")
                    ForEach(shown.facts?.fixtureKinds ?? [], id: \.0) { Text($0.1).tag($0.0) }
                }
                .labelsHidden().fixedSize()
            }
            JobField(label: "Description", example: "Vise jaw, 100 mm machine vise", text: $draft.description)
            JobField(label: "Note · optional", example: "Soft jaws", text: $draft.note)
            if touched { Problems(problems: shown.problems) }
            JobSheetActions(title: "Declare fixture", systemImage: "square.stack.3d.up", enabled: shown.spec != nil) {
                await store.declareFixture(shown)
            }
        }
        .onChange(of: draft) { _ in touched = true }
    }

    private var withFacts: FixtureDraft {
        var shown = draft
        shown.facts = draft.facts ?? store.jobRecordFormFacts
        return shown
    }
}
