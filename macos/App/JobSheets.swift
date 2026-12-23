import AppKit
import SwiftUI

// The sheets of a job's Run and Gate tabs. Each sends one hub command: a named person accepts a
// finding, approves a result or records a qualification step (with its evidence file stored first),
// and the shop declares the stock or a fixture the gate asks for. The app checks syntax only; every
// rule is the hub's, and a refusal stays in the sheet word for word.

/// One sheet of a job page, with what it acts on. Each opens only from an entry of the hub's `allowed`.
enum JobSheet: Identifiable {
    case accept(result: String, finding: JobFinding)
    /// `notChecked` are the part's requirements the hub could not check, which the approval covers.
    case approve(result: String, manifest: String, program: String?, notChecked: [String])
    case withdrawApproval(result: String, givenBy: [String], released: Bool)
    case qualify(result: String, step: Int, qualification: JobQualification)
    case declareStock(id: String)
    case declareFixture(id: String)
    /// Stock or a fixture declared from the job editor, under an id the person types.
    case newStock
    case newFixture
    /// The sourcing policy's form, opened from the Gate tab when the hub says the reader is not a
    /// declared approver.
    case declareApprovers

    var id: String {
        switch self {
        case .accept(let result, let finding): "accept:\(result):\(finding.id)"
        case .approve(let result, _, _, _): "approve:\(result)"
        case .withdrawApproval(let result, _, _): "withdraw-approval:\(result)"
        case .qualify(let result, let step, _): "qualify:\(result):\(step)"
        case .declareStock(let id): "stock:\(id)"
        case .declareFixture(let id): "fixture:\(id)"
        case .newStock: "new-stock"
        case .newFixture: "new-fixture"
        case .declareApprovers: "declare-approvers"
        }
    }
}

struct JobSheetView: View {
    let sheet: JobSheet
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        switch sheet {
        case .accept(let result, let finding): AcceptFindingSheet(result: result, finding: finding)
        case .approve(let result, let manifest, let program, let notChecked):
            ApproveSheet(result: result, manifest: manifest, program: program, notChecked: notChecked)
        case .withdrawApproval(let result, let givenBy, let released):
            WithdrawApprovalSheet(result: result, givenBy: givenBy, released: released)
        case .qualify(let result, let step, let qualification): QualifySheet(result: result, step: step, qualification: qualification)
        case .declareStock(let id): DeclareStockSheet(draft: StockDraft(id: id, facts: store.jobRecordFormFacts))
        case .declareFixture(let id): DeclareFixtureSheet(draft: FixtureDraft(id: id, facts: store.jobRecordFormFacts))
        case .newStock: DeclareStockSheet(draft: StockDraft(id: "", facts: store.jobRecordFormFacts), typesID: true)
        case .newFixture: DeclareFixtureSheet(draft: FixtureDraft(id: "", facts: store.jobRecordFormFacts), typesID: true)
        case .declareApprovers: DeclareApproversSheet()
        }
    }
}

/// The hub's refusal in full: its summary, each finding on its own line and what it says to do next.
struct JobRefusal: View {
    let banner: Banner
    var tone: Tone = .critical

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: tone == .critical ? "xmark.octagon" : "exclamationmark.triangle")
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(tone.color)
                .frame(width: 22, height: 22)
                .background(RoundedRectangle(cornerRadius: 6, style: .continuous).fill(tone.color.opacity(0.12)))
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
        ToolSheetFrame(title: "Accept this finding",
                       message: "A named person accepts one blocking finding of this manifest, with a reason. The acceptance holds for this manifest only: a re-measured tool or a changed job gives a new manifest, and the finding must be accepted again.", width: 540) {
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
            SheetActions(title: "Accept finding", systemImage: "checkmark",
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
    let notChecked: [String]
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        ToolSheetFrame(title: "Approve this result for release",
                       message: "A named person approves this manifest and its program. The approval names both digests: a run on a changed manifest needs approving again, and so does a change to the part's requirements, answers or inspection. Approving releases nothing; the gate still decides at export.", width: 540) {
            VStack(spacing: 8) {
                DigestRow(label: "Result", digest: result)
                DigestRow(label: "Manifest", digest: manifest)
                DigestRow(label: "Program", digest: program ?? "—")
                ActingAs()
            }
            .padding(12)
            .background(RoundedRectangle(cornerRadius: Metric.smallRadius, style: .continuous).fill(Palette.well))
            if !notChecked.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    Text("The hub cannot check these requirements of the part, so your approval covers them:")
                        .font(Typeface.ui(12.5, .semibold)).foregroundStyle(Palette.text)
                    ForEach(Array(notChecked.enumerated()), id: \.offset) { _, requirement in
                        Text(requirement).font(Typeface.caption).foregroundStyle(Palette.text)
                    }
                }
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            SheetActions(title: "Approve", systemImage: "checkmark.seal") {
                await store.approveJob(result: result)
            }
        }
    }
}

// MARK: - Take an approval back

private struct WithdrawApprovalSheet: View {
    let result: String
    let givenBy: [String]
    let released: Bool
    @EnvironmentObject private var store: WorkspaceStore
    @State private var reason = ""

    var body: some View {
        let reason = reason.trimmingCharacters(in: .whitespacesAndNewlines)
        ToolSheetFrame(title: "Take back the approval",
                       message: "The program cannot be exported until a named person approves it again. The approval, who took it back and why stay on record.", width: 540) {
            VStack(spacing: 8) {
                DigestRow(label: "Result", digest: result)
                KeyValueRow(key: "Approved by", value: givenBy.joined(separator: ", "))
                ActingAs()
            }
            .padding(12)
            .background(RoundedRectangle(cornerRadius: Metric.smallRadius, style: .continuous).fill(Palette.well))
            if released {
                AlertRow(text: "This program was released already. Taking the approval back does not stop a file that has left the hub: find it and take it off the machine.", tone: .warning)
            }
            LabeledField(label: "Reason") {
                TextField("e.g. The vise jaw is cracked", text: $reason, axis: .vertical)
                    .lineLimit(2...5).textFieldStyle(.plain).fieldStyle()
            }
            SheetActions(title: "Take back approval", systemImage: "arrow.uturn.backward", enabled: !reason.isEmpty) {
                await store.withdrawApproval(result: result, reason: reason)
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

    /// An example note that fits the step, in the hub's order of the four steps.
    private var noteExample: String {
        switch step {
        case 1: "Both decoders agreed on every program in the suite"
        case 2: "Air cut 50 mm above the vise at 10% rapid, hand on feed hold"
        case 3: "Test part cut in machining wax; no gouges or missed features"
        default: "Measured with calipers; every size within its tolerance"
        }
    }

    var body: some View {
        let title = qualification.steps.first { $0.id == step }?.title
        ToolSheetFrame(title: "Record qualification step \(step) of 4",
                       message: "\(title.map { "\($0). " } ?? "")A step is your statement, with a stored file that shows it was done. The hub checks only the order and that the file is stored, not what it shows.", width: 540) {
            VStack(spacing: 8) {
                ForEach(qualification.key, id: \.label) { row in
                    if row.label == JobQualification.digestLabel {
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
            FormField(label: "Note · optional", example: noteExample, text: $note, mono: false)
            Text("The evidence file is stored in this workspace first, then the step names its digest. If the hub refuses the step, the stored file stays and nothing else changes.")
                .font(Typeface.caption).foregroundStyle(Palette.tertiary).fixedSize(horizontal: false, vertical: true)
            SheetActions(title: "Record step \(step)", systemImage: "checkmark", enabled: evidence != nil) {
                guard let evidence else { return false }
                return await store.qualifyJob(result: result, step: step, evidence: evidence, note: note)
            }
        }
    }
}

// MARK: - Declare approvers

/// The Sourcing tab's policy form in a sheet, so a person who only machines parts can name approvers.
private struct DeclareApproversSheet: View {
    @EnvironmentObject private var store: WorkspaceStore
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        let policy = store.state.products.policy
        ToolSheetFrame(title: policy == nil ? "Declare approvers" : "Change the approvers",
                       message: "Accepting a finding, approving a release and recording a qualification step need a person named in this workspace's sourcing policy, the same list that approves purchases. \(policy == nil ? "No policy is declared yet, so this also sets how long offers stay valid and the GST rate." : "The new policy replaces the old one from now on; only a person it names now can change it.")",
                       width: 880) {
            PolicyForm(policy: policy, cancel: { dismiss() }, declared: { dismiss() }, showsRefusal: true)
        }
    }
}

// MARK: - Declare stock

private struct DeclareStockSheet: View {
    @State var draft: StockDraft
    /// Opened from the job editor: the person types the id.
    var typesID = false
    @EnvironmentObject private var store: WorkspaceStore
    @State private var touched = false

    var body: some View {
        // The hub's shapes, read now: the shop records read may land after the sheet opened.
        let shown = withFacts
        ToolSheetFrame(title: typesID ? "Declare stock" : "Declare stock \(draft.id)",
                       message: typesID
                           ? "A blank in the shop, \(store.shopTenant), under an identifier you choose. Give what the shop holds: the gate compares its material and size with the job. A record is never changed; a different blank needs a new identifier."
                           : "A blank in the shop, \(store.shopTenant), under the identifier the job names. Give what the shop holds: the gate compares its material and size with the job. A record is never changed; a different blank needs a new identifier in the job.",
                       width: 560) {
            if typesID {
                FormField(label: "Stock id", example: "stock-al6061-40x30x12", text: $draft.id)
            }
            HStack(alignment: .top, spacing: 12) {
                FormField(label: "Material", example: "6061-T6", text: $draft.material, mono: false)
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
                    FormField(label: "X · mm", example: "40", text: $draft.x)
                    FormField(label: "Y · mm", example: "30", text: $draft.y)
                    FormField(label: "Z · mm", example: "12", text: $draft.z)
                }
            } else if draft.shape == "round_bar" {
                HStack(spacing: 12) {
                    FormField(label: "Diameter · mm", example: "25", text: $draft.diameter)
                    FormField(label: "Length · mm", example: "60", text: $draft.length)
                }
            }
            HStack(spacing: 12) {
                FormField(label: "Supplier · optional", example: "Metal merchant", text: $draft.supplier, mono: false)
                FormField(label: "Note · optional", example: "Sawn to length", text: $draft.note, mono: false)
            }
            if touched { Problems(problems: shown.problems) }
            SheetActions(title: "Declare stock", systemImage: "shippingbox", enabled: shown.spec != nil) {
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
    /// Opened from the job editor: the person types the id.
    var typesID = false
    @EnvironmentObject private var store: WorkspaceStore
    @State private var touched = false

    var body: some View {
        // The hub's kinds, read now: the shop records read may land after the sheet opened.
        let shown = withFacts
        ToolSheetFrame(title: typesID ? "Declare fixture" : "Declare fixture \(draft.id)",
                       message: typesID
                           ? "A piece of workholding in the shop, \(store.shopTenant), under an identifier you choose. A record is never changed; different workholding needs a new identifier."
                           : "A piece of workholding in the shop, \(store.shopTenant), under the identifier the job names. A record is never changed; different workholding needs a new identifier in the job.", width: 540) {
            if typesID {
                FormField(label: "Fixture id", example: "vise-jaw-front", text: $draft.id)
            }
            LabeledField(label: "Kind") {
                Picker("", selection: $draft.kind) {
                    Text("Choose…").tag("")
                    ForEach(shown.facts?.fixtureKinds ?? [], id: \.0) { Text($0.1).tag($0.0) }
                }
                .labelsHidden().fixedSize()
            }
            FormField(label: "Description", example: "Vise jaw, 100 mm machine vise", text: $draft.description, mono: false)
            FormField(label: "Note · optional", example: "Soft jaws", text: $draft.note, mono: false)
            if touched { Problems(problems: shown.problems) }
            SheetActions(title: "Declare fixture", systemImage: "square.stack.3d.up", enabled: shown.spec != nil) {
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
